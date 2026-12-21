"""User games: the /games menu, rock-paper-scissors and the /dice shortcut, one play per day."""

from __future__ import annotations

import random
from dataclasses import dataclass
from datetime import datetime, timedelta

from telethon import Button, events
from telethon.tl.functions.messages import SendMediaRequest
from telethon.tl.types import InputMediaDice

from app.db.crud.settings import SettingsManager
from app.db.crud.user import UserCRUD, update_Money
from app.db.crud.wallet_ledger import Reason
from app.db.models.settings import DEFAULT_CORE_SETTINGS
from app.logger import LogType, get_logger
from app.services.log_language import lt
from app.telegram.plugins import PluginContext
from app.telegram.shared.utils.logging import send_log_message
from app.telegram.shared.utils.maintenance import bot_is_offline
from app.telegram.shared.utils.rate_limit import debounce_callback

MODULE_NAME = "user.games"
MODULE_VERSION = "1.1.0"
MODULE_DESCRIPTION = "User games and rewards"

logger = get_logger(__name__)

REWARDS = [500, 600, 700, 800, 900, 1000, 2000, 3000, 4000, 5000, 6000, 10000]
DICE_SHORTCUT_REWARDS = [1000, 1500, 2000, 3000]
RPS_TIE_PRIZE = 200
RPS_EMOJIS = {"rock": "🪨", "paper": "📄", "scissors": "✂️"}
RPS_NAMES = {"rock": "سنگ", "paper": "کاغذ", "scissors": "قیچی"}
RPS_BEATS = {"rock": "scissors", "paper": "rock", "scissors": "paper"}

LOSE_TAIL = " متأسفانه برنده نشدید. 😥 شانس خود را فردا دوباره امتحان کنید! 🍀"
GAMES_MENU = (
    "🎮 **منوی بازی‌های جذاب** 🎮\n\n"
    "🎲 تاس - شانس برنده شدن با عدد 6\n"
    "🎯 دارت - امتیاز بالا برای برنده شدن\n"
    "🏀 بسکتبال - شوت موفق برای برنده شدن\n"
    "⚽ فوتبال - گل زدن برای برنده شدن\n"
    "🎳 بولینگ - استرایک برای برنده شدن\n"
    "✂️ سنگ کاغذ قیچی - رقابت با ربات\n"
    "💡 هر بازی روزی یکبار قابل انجام است!"
)
GAMES_DISABLED_TEXT = "🎮 بخش بازیها در حال حاضر غیرفعال است."
RPS_HEADER = "✂️ **بازی سنگ کاغذ قیچی** ✂️\n\n"


@dataclass(frozen=True)
class DiceGame:
    emoji: str
    min_win: int
    win_how: str
    log_how: str
    lose: str
    log_how_en: str = ""


DICE_GAMES: dict[str, DiceGame] = {
    "dice": DiceGame(
        "🎲", 6, "با آوردن عدد 6", "با انداختن تاس، عدد 6 آورد", "🎲 تاس شما روی عدد {value} ایستاد!", "rolled a 6"
    ),
    "darts": DiceGame(
        "🎯",
        6,
        "با امتیاز {value}",
        "با دارت، امتیاز {value} آورد",
        "🎯 دارت شما روی امتیاز {value} ایستاد!",
        "scored {value} at darts",
    ),
    "basketball": DiceGame(
        "🏀", 4, "با شوت موفق", "با بسکتبال، شوت موفق زد", "🏀 شوت شما موفق نبود!", "scored a basketball shot"
    ),
    "football": DiceGame("⚽", 6, "با گل زدن", "با فوتبال، گل زد", "⚽ گل شما موفق نبود!", "scored a football goal"),
    "slot": DiceGame(
        "🎰", 6, "با ترکیب موفق", "با ماشین اسلات، ترکیب موفق کرد", "🎰 ترکیب شما موفق نبود!", "hit a slot-machine win"
    ),
    "bowling": DiceGame(
        "🎳", 6, "با استرایک", "با بولینگ، استرایک کرد", "🎳 استرایک شما موفق نبود!", "bowled a strike"
    ),
}


def _win_text(how: str, prize: int) -> str:
    return f"🎉 تبریک می‌گم! شانس با شما یار بود و {how} مبلغ {prize:,} تومان به حساب شما اضافه شد! 💰"


def _balance_button(label: str, amount: int) -> list:
    return [Button.inline(f"💳 {label}: {amount:,} تومان", data="no_action")]


def _menu_buttons() -> list:
    return [
        [Button.inline("🎲 تاس", "game_dice"), Button.inline("🎯 دارت", "game_darts")],
        [Button.inline("🏀 بسکتبال", "game_basketball"), Button.inline("⚽ فوتبال", "game_football")],
        [Button.inline("✂️ سنگ کاغذ قیچی", "game_rps"), Button.inline("🎳 بولینگ", "game_bowling")],
    ]


def _rps_buttons() -> list:
    return [
        [Button.inline("🪨 سنگ", "rps_rock"), Button.inline("📄 کاغذ", "rps_paper")],
        [Button.inline("✂️ قیچی", "rps_scissors")],
    ]


def _remaining(last_play: float | None) -> str | None:
    """Time left until the next play, or None when the user can play now."""
    left = datetime.fromtimestamp(last_play or 0) + timedelta(days=1) - datetime.now()
    if left.total_seconds() <= 0:
        return None
    hours, rest = divmod(left.seconds, 3600)
    minutes, seconds = divmod(rest, 60)
    parts = [(left.days, "روز"), (hours, "ساعت"), (minutes, "دقیقه"), (seconds, "ثانیه")]
    return ",".join(f"{amount} {unit}" for amount, unit in parts if amount > 0)


async def _roll(event, emoji: str) -> int:
    updates = await event.client(
        SendMediaRequest(peer=event.sender_id, media=InputMediaDice(emoticon=emoji), message="")
    )
    await UserCRUD().update_user(user_id=event.sender_id, last_dice_roll=datetime.now().timestamp())
    return updates.updates[1].message.media.value


async def _games_enabled() -> bool:
    settings = await SettingsManager().get_settings()
    default = DEFAULT_CORE_SETTINGS["games_mode"]
    return bool(default if settings is None else getattr(settings, "games_mode", default))


async def _callback_blocked(event) -> bool:
    """Answer a game callback with an alert while the games are turned off."""
    if await _games_enabled():
        return False
    await event.answer(GAMES_DISABLED_TEXT, alert=True)
    return True


@bot_is_offline
async def games_command(event) -> None:
    if not await _games_enabled():
        await event.reply(GAMES_DISABLED_TEXT)
        raise events.StopPropagation
    await event.reply(GAMES_MENU, buttons=_menu_buttons())
    raise events.StopPropagation


@bot_is_offline
@debounce_callback()
async def back_to_games(event) -> None:
    if await _callback_blocked(event):
        return
    await event.edit(GAMES_MENU, buttons=_menu_buttons())


@bot_is_offline
async def dice_shortcut(event) -> None:
    if not await _games_enabled():
        await event.reply(GAMES_DISABLED_TEXT)
        raise events.StopPropagation
    user_id = event.sender_id
    user = await UserCRUD().read_user(user_id)
    remaining = _remaining(user.last_dice_roll if user else None)
    if remaining:
        await event.reply(
            f"<blockquote expandable>👻 شما بعد از {remaining} دیگر مجدد میتونید تاس بندازید</blockquote>",
            parse_mode="html",
        )
        raise events.StopPropagation

    value = await _roll(event, "🎲")
    if value == 6:
        prize = random.choice(DICE_SHORTCUT_REWARDS)
        new_amount = await update_Money(user_id=user_id, Money=prize, reason=Reason.GAME_PRIZE)
        await event.reply(_win_text("با آوردن عدد 6", prize), buttons=_balance_button("موجودی جدید شما", new_amount))
        await send_log_message(
            LogType.OTHER,
            message=lt(
                f"🎲 کاربر خوش‌شانس {user_id} با انداختن تاس، عدد 6 آورد و برنده مبلغ {prize:,} تومان شد! 🎉",
                f"🎲 Lucky user {user_id} rolled a 6 and won {prize:,} toman! 🎉",
            ),
            buttons=_balance_button("موجودی جدید کاربر", new_amount),
        )
    else:
        await event.reply(f"🎲 تاس شما روی عدد {value} ایستاد!{LOSE_TAIL}")
        await send_log_message(
            LogType.OTHER,
            message=lt(
                f"🎲 کاربر {user_id} با انداختن تاس، عدد {value} را آورد. متأسفانه برنده نشد. 😥",
                f"🎲 User {user_id} rolled a {value} and did not win. 😥",
            ),
            buttons=_balance_button("موجودی فعلی کاربر", getattr(user, "amount", 0)),
        )
    raise events.StopPropagation


@bot_is_offline
@debounce_callback()
async def play_game(event) -> None:
    if await _callback_blocked(event):
        return
    game_key = event.data.decode().split("_", 1)[1]
    user_id = event.sender_id
    user = await UserCRUD().read_user(user_id)
    remaining = _remaining(user.last_dice_roll if user else None)
    if remaining:
        await event.edit(
            f"<blockquote expandable>🎮 شما بعد از {remaining} دیگر مجدد میتونید بازی کنید</blockquote>",
            parse_mode="html",
        )
        return

    if game_key == "rps":
        await UserCRUD().update_user(user_id=user_id, last_dice_roll=datetime.now().timestamp())
        await event.edit(f"{RPS_HEADER}انتخاب کنید:", buttons=_rps_buttons())
        return

    game = DICE_GAMES.get(game_key)
    if game is None:
        return
    value = await _roll(event, game.emoji)
    logger.info("%s: %s", game_key, value)
    if value < game.min_win:
        await event.edit(game.lose.format(value=value) + LOSE_TAIL)
        return

    prize = random.choice(REWARDS)
    new_amount = await update_Money(user_id=user_id, Money=prize, reason=Reason.GAME_PRIZE)
    await event.edit(
        _win_text(game.win_how.format(value=value), prize), buttons=_balance_button("موجودی جدید شما", new_amount)
    )
    await send_log_message(
        LogType.OTHER,
        message=lt(
            f"{game.emoji} کاربر خوش‌شانس {user_id} {game.log_how.format(value=value)} و برنده مبلغ {prize:,} تومان شد! 🎉",
            f"{game.emoji} Lucky user {user_id} {game.log_how_en.format(value=value)} and won {prize:,} toman! 🎉",
        ),
    )


@bot_is_offline
@debounce_callback()
async def rps_choice(event) -> None:
    if await _callback_blocked(event):
        return
    choice = event.data.decode().split("_", 1)[1]
    if choice not in RPS_BEATS:
        return
    user_id = event.sender_id
    await UserCRUD().update_user(user_id=user_id, last_dice_roll=datetime.now().timestamp())

    bot_choice = random.choice(list(RPS_BEATS))
    text = (
        f"{RPS_HEADER}شما: {RPS_EMOJIS[choice]} {RPS_NAMES[choice]}\n"
        f"ربات: {RPS_EMOJIS[bot_choice]} {RPS_NAMES[bot_choice]}\n\n"
    )
    if choice == bot_choice:
        prize = RPS_TIE_PRIZE
        text += f"🤝 مساوی! جایزه تسلی {prize:,} تومان!"
    elif RPS_BEATS[choice] == bot_choice:
        prize = random.choice(REWARDS)
        text += f"🎉 تبریک! شما برنده شدید و {prize:,} تومان جایزه گرفتید!"
    else:
        await event.edit(text + "😔 متأسفانه این بار برنده نشدید! شانس خود را فردا دوباره امتحان کنید! 🍀")
        return

    new_amount = await update_Money(user_id=user_id, Money=prize, reason=Reason.GAME_PRIZE)
    await event.edit(text, buttons=_balance_button("موجودی جدید", new_amount))
    await send_log_message(
        LogType.OTHER,
        message=lt(
            f"✂️ کاربر {user_id} در سنگ کاغذ قیچی {prize:,} تومان برنده شد! 🎉",
            f"✂️ User {user_id} won {prize:,} toman at rock-paper-scissors! 🎉",
        ),
    )


def setup(kenzo: PluginContext) -> None:
    kenzo.add_event_handler(
        dice_shortcut, events.NewMessage(incoming=True, pattern=r"^/dice$", func=lambda e: not e.is_channel)
    )
    kenzo.add_event_handler(games_command, events.NewMessage(pattern="/games"))
    kenzo.add_event_handler(back_to_games, events.CallbackQuery(data=b"back_to_games"))
    kenzo.add_event_handler(play_game, events.CallbackQuery(pattern=rb"game_.*"))
    kenzo.add_event_handler(rps_choice, events.CallbackQuery(pattern=rb"rps_.*"))
