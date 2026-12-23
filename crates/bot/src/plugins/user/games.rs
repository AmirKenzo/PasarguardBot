use crate::keyboards::registry::static_text;
use anyhow::Context as _;
use grammers_tl_types as tl;
use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, tr};
use pgb_core::send_queue::Button;
use pgb_core::time::now_secs;
use pgb_domain::db::SqlValue;
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::settings as settings_repo;
use pgb_domain::repo::user::{add_money, read_user, update_user};
use pgb_domain::repo::wallet_ledger::{Change, Reason};
use pgb_services::Ctx;
use pgb_services::LogText;
use pgb_services::payments::support::log_type;
use rand::seq::IndexedRandom;

use crate::framework::{
    CallbackEvent, CallbackFilter, EventCommon, HandlerResult, MessageEvent, MessageFilter, stop_propagation,
};
use crate::keyboards::markup::InlineButton;
use crate::middlewares::maintenance::bot_is_offline;
use crate::plugins::PluginContext;
use crate::plugins::user::offline_callback;
use crate::shared::guards::callback_guards::notify_session_expired;
use crate::shared::utils::rate_limit::{DEFAULT_DEBOUNCE_SECONDS, debounce_callback};

pub const MODULE_NAME: &str = "user.games";
pub const MODULE_DESCRIPTION: &str = "User games and rewards";

const REWARDS: [i64; 12] = [500, 600, 700, 800, 900, 1000, 2000, 3000, 4000, 5000, 6000, 10000];
const DICE_SHORTCUT_REWARDS: [i64; 4] = [1000, 1500, 2000, 3000];
const RPS_TIE_PRIZE: i64 = 200;
const RPS_TURN_TTL_SECS: i64 = 86_400;
const RPS_CHOICES: [&str; 3] = ["rock", "paper", "scissors"];
const GAMES_MODE_KEY: &str = "games_mode";

struct DiceGame {
    emoji: &'static str,
    min_win: i64,
    win_how: &'static str,
    log_how: &'static str,
    lose: &'static str,
}

const DICE_GAMES: [(&str, DiceGame); 6] = [
    (
        "dice",
        DiceGame {
            emoji: "🎲",
            min_win: 6,
            win_how: "games.dice_win",
            log_how: "games.log_dice",
            lose: "games.dice_lose",
        },
    ),
    (
        "darts",
        DiceGame {
            emoji: "🎯",
            min_win: 6,
            win_how: "games.darts_win",
            log_how: "games.log_darts",
            lose: "games.darts_lose",
        },
    ),
    (
        "basketball",
        DiceGame {
            emoji: "🏀",
            min_win: 4,
            win_how: "games.basketball_win",
            log_how: "games.log_basketball",
            lose: "games.basketball_lose",
        },
    ),
    (
        "football",
        DiceGame {
            emoji: "⚽",
            min_win: 6,
            win_how: "games.football_win",
            log_how: "games.log_football",
            lose: "games.football_lose",
        },
    ),
    (
        "slot",
        DiceGame {
            emoji: "🎰",
            min_win: 6,
            win_how: "games.slot_win",
            log_how: "games.log_slot",
            lose: "games.slot_lose",
        },
    ),
    (
        "bowling",
        DiceGame {
            emoji: "🎳",
            min_win: 6,
            win_how: "games.bowling_win",
            log_how: "games.log_bowling",
            lose: "games.bowling_lose",
        },
    ),
];

pub fn setup(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    plugin.on_message(
        MessageFilter::new()
            .incoming()
            .pattern(r"^/dice$")
            .func_sync(|event| !event.is_channel()),
        bot_is_offline(dice_shortcut),
    )?;
    plugin.on_message(
        MessageFilter::new().pattern(r"^/games"),
        bot_is_offline(games_command),
    )?;
    plugin.on_callback(
        CallbackFilter::new().data("back_to_games"),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, offline_callback(back_to_games)),
    )?;
    plugin.on_callback(
        CallbackFilter::new().pattern(r"^game_.*"),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, offline_callback(play_game)),
    )?;
    plugin.on_callback(
        CallbackFilter::new().pattern(r"^rps_.*"),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, offline_callback(rps_choice)),
    )?;
    Ok(())
}

fn win_text(how: &str, prize: i64) -> String {
    tr("games.win", &[("how", &how), ("prize", &fmt_int_commas(prize))])
}

fn balance_rows(key: &str, amount: i64) -> Vec<Vec<InlineButton>> {
    vec![vec![InlineButton::inline(
        tr(key, &[("balance", &fmt_int_commas(amount))]),
        "no_action",
    )]]
}

async fn log_with_balance(ctx: &Ctx, log: LogText, button_key: &str, amount: i64) {
    let label = LogText::t(button_key, &[("balance", &fmt_int_commas(amount))]);
    let button = Button::callback(ctx.render_log_button(label).await, b"no_action");
    ctx.enqueue_log_with_buttons(log_type::OTHER, log, vec![vec![button]])
        .await;
}

fn game_won_log(game: &DiceGame, user_id: i64, value: i64, prize: i64) -> LogText {
    let half = |lang| {
        let how = I18n::global().t(game.log_how, Some(lang), &[("value", &value)]);
        I18n::global().t(
            "admin_logs.game_won",
            Some(lang),
            &[
                ("emoji", &game.emoji),
                ("user_id", &user_id),
                ("how", &how),
                ("prize", &fmt_int_commas(prize)),
            ],
        )
    };
    LogText::new(half(DEFAULT_LANGUAGE), half("en"))
}

fn menu_rows() -> Vec<Vec<InlineButton>> {
    vec![
        vec![
            InlineButton::inline(static_text("games.dice_button"), "game_dice"),
            InlineButton::inline(static_text("games.darts_button"), "game_darts"),
        ],
        vec![
            InlineButton::inline(static_text("games.basketball_button"), "game_basketball"),
            InlineButton::inline(static_text("games.football_button"), "game_football"),
        ],
        vec![
            InlineButton::inline(static_text("games.rps_button"), "game_rps"),
            InlineButton::inline(static_text("games.bowling_button"), "game_bowling"),
        ],
    ]
}

fn rps_rows() -> Vec<Vec<InlineButton>> {
    vec![
        vec![
            InlineButton::inline(static_text("games.rock_button"), "rps_rock"),
            InlineButton::inline(static_text("games.paper_button"), "rps_paper"),
        ],
        vec![InlineButton::inline(
            static_text("games.scissors_button"),
            "rps_scissors",
        )],
    ]
}

fn rps_emoji(choice: &str) -> &'static str {
    match choice {
        "rock" => "🪨",
        "paper" => "📄",
        _ => "✂️",
    }
}

fn rps_name(choice: &str) -> &'static str {
    match choice {
        "rock" => static_text("games.rock"),
        "paper" => static_text("games.paper"),
        _ => static_text("games.scissors"),
    }
}

fn rps_beats(choice: &str) -> &'static str {
    match choice {
        "rock" => "scissors",
        "paper" => "rock",
        _ => "paper",
    }
}

fn remaining(last_play: Option<i64>) -> Option<String> {
    let left = last_play.unwrap_or(0) + 86_400 - now_secs();
    if left <= 0 {
        return None;
    }
    let (days, rest) = (left / 86_400, left % 86_400);
    let (hours, rest) = (rest / 3_600, rest % 3_600);
    let (minutes, seconds) = (rest / 60, rest % 60);
    let text = [
        (days, "games.days"),
        (hours, "games.hours"),
        (minutes, "games.minutes"),
        (seconds, "games.seconds"),
    ]
    .iter()
    .filter(|(amount, _)| *amount > 0)
    .map(|(amount, key)| tr(key, &[("count", amount)]))
    .collect::<Vec<_>>()
    .join(",");
    (!text.is_empty()).then_some(text)
}

fn dice_value_from_message(message: &tl::enums::Message) -> Option<i32> {
    let tl::enums::Message::Message(message) = message else {
        return None;
    };
    match message.media.as_ref()? {
        tl::enums::MessageMedia::Dice(dice) => Some(dice.value),
        _ => None,
    }
}

fn dice_value(updates: &tl::enums::Updates) -> Option<i32> {
    let updates = match updates {
        tl::enums::Updates::Updates(body) => &body.updates,
        tl::enums::Updates::Combined(body) => &body.updates,
        _ => return None,
    };
    updates.iter().find_map(|update| match update {
        tl::enums::Update::NewMessage(update) => dice_value_from_message(&update.message),
        tl::enums::Update::NewChannelMessage(update) => dice_value_from_message(&update.message),
        _ => None,
    })
}

async fn set_last_roll(ctx: &Ctx, user_id: i64) -> anyhow::Result<()> {
    update_user(
        &ctx.app.db,
        user_id,
        vec![("last_dice_roll", SqlValue::from(now_secs()))],
    )
    .await?;
    Ok(())
}

async fn roll(ctx: &Ctx, user_id: i64, emoji: &str) -> anyhow::Result<i64> {
    let peer = ctx.tg.resolve_peer(user_id).await?;
    let updates = ctx
        .tg
        .invoke(tl::functions::messages::SendMedia {
            silent: false,
            background: false,
            clear_draft: false,
            noforwards: false,
            update_stickersets_order: false,
            invert_media: false,
            allow_paid_floodskip: false,
            peer,
            reply_to: None,
            media: tl::enums::InputMedia::Dice(tl::types::InputMediaDice {
                emoticon: emoji.to_string(),
            }),
            message: String::new(),
            random_id: rand::random(),
            reply_markup: None,
            entities: None,
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            allow_paid_stars: None,
            suggested_post: None,
        })
        .await?;
    set_last_roll(ctx, user_id).await?;
    let value = dice_value(&updates).context("dice result missing from send response")?;
    Ok(i64::from(value))
}

fn pick(values: &[i64]) -> i64 {
    values.choose(&mut rand::rng()).copied().unwrap_or(0)
}

async fn games_enabled(ctx: &Ctx) -> bool {
    settings_repo::get_settings(&ctx.app.db)
        .await
        .is_none_or(|settings| settings.flag(GAMES_MODE_KEY))
}

async fn callback_blocked(event: &CallbackEvent) -> anyhow::Result<bool> {
    if games_enabled(event.ctx()).await {
        return Ok(false);
    }
    event
        .answer()
        .message(static_text("games.disabled"))
        .alert(true)
        .send()
        .await?;
    Ok(true)
}

async fn games_command(event: MessageEvent) -> HandlerResult {
    if !games_enabled(event.ctx()).await {
        event.reply(static_text("games.disabled")).await?;
        return stop_propagation();
    }
    event
        .reply(static_text("games.menu"))
        .buttons(menu_rows())
        .await?;
    stop_propagation()
}

async fn back_to_games(event: CallbackEvent) -> HandlerResult {
    if callback_blocked(&event).await? {
        return Ok(());
    }
    event
        .edit(static_text("games.menu"))
        .buttons(menu_rows())
        .send()
        .await?;
    Ok(())
}

async fn dice_shortcut(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    if !games_enabled(&ctx).await {
        event.reply(static_text("games.disabled")).await?;
        return stop_propagation();
    }
    let user_id = event.sender_id();
    let user = read_user(&ctx.app.db, user_id).await?;
    if let Some(left) = remaining(user.as_ref().and_then(|u| u.last_dice_roll)) {
        event
            .reply(tr("games.wait_dice", &[("left", &left)]))
            .html()
            .await?;
        return stop_propagation();
    }

    let value = roll(&ctx, user_id, "🎲").await?;
    if value == 6 {
        let prize = pick(&DICE_SHORTCUT_REWARDS);
        let new_amount = add_money(&ctx.app.db, user_id, prize, &Change::new(Reason::GamePrize))
            .await?
            .unwrap_or(0);
        event
            .reply(win_text(static_text("games.dice_win"), prize))
            .buttons(balance_rows("games.balance_after_win", new_amount))
            .await?;
        log_with_balance(
            &ctx,
            LogText::t(
                "admin_logs.dice_won",
                &[("user_id", &user_id), ("prize", &fmt_int_commas(prize))],
            ),
            "admin_logs.balance_new_button",
            new_amount,
        )
        .await;
    } else {
        event.reply(tr("games.dice_lose", &[("value", &value)])).await?;
        let amount = user.and_then(|u| u.amount).unwrap_or(0);
        log_with_balance(
            &ctx,
            LogText::t(
                "admin_logs.dice_lost",
                &[("user_id", &user_id), ("value", &value)],
            ),
            "admin_logs.balance_current_button",
            amount,
        )
        .await;
    }
    stop_propagation()
}

fn rps_turn_key(ctx: &Ctx, user_id: i64) -> String {
    ctx.app.redis.key(&format!("games:rps_turn:{user_id}"))
}

async fn open_rps_turn(ctx: &Ctx, user_id: i64) {
    let Some(mut conn) = ctx.app.redis.get().await else {
        return;
    };
    let stored: redis::RedisResult<()> = redis::cmd("SET")
        .arg(rps_turn_key(ctx, user_id))
        .arg(1)
        .arg("EX")
        .arg(RPS_TURN_TTL_SECS)
        .query_async(&mut conn)
        .await;
    if let Err(err) = stored {
        tracing::warn!("failed to store the rps turn of {user_id}: {err}");
    }
}

// Each opened menu pays at most once; without Redis the choice is let through.
async fn take_rps_turn(ctx: &Ctx, user_id: i64) -> bool {
    let Some(mut conn) = ctx.app.redis.get().await else {
        return true;
    };
    let removed: redis::RedisResult<i64> = redis::cmd("DEL")
        .arg(rps_turn_key(ctx, user_id))
        .query_async(&mut conn)
        .await;
    match removed {
        Ok(count) => count > 0,
        Err(err) => {
            tracing::warn!("failed to take the rps turn of {user_id}: {err}");
            true
        }
    }
}

async fn play_game(event: CallbackEvent) -> HandlerResult {
    if callback_blocked(&event).await? {
        return Ok(());
    }
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let game_key = event
        .data_str()
        .split_once('_')
        .map_or_else(String::new, |(_, key)| key.to_string());
    let user = read_user(&ctx.app.db, user_id).await?;
    if let Some(left) = remaining(user.as_ref().and_then(|u| u.last_dice_roll)) {
        event
            .edit(tr("games.wait", &[("left", &left)]))
            .html()
            .send()
            .await?;
        return Ok(());
    }

    if game_key == "rps" {
        set_last_roll(&ctx, user_id).await?;
        open_rps_turn(&ctx, user_id).await;
        event
            .edit(tr("games.rps_pick", &[]))
            .buttons(rps_rows())
            .send()
            .await?;
        return Ok(());
    }

    let Some((_, game)) = DICE_GAMES.iter().find(|(key, _)| *key == game_key) else {
        return Ok(());
    };
    let value = roll(&ctx, user_id, game.emoji).await?;
    tracing::info!("{game_key}: {value}");
    if value < game.min_win {
        event.edit(tr(game.lose, &[("value", &value)])).send().await?;
        return Ok(());
    }

    let prize = pick(&REWARDS);
    let new_amount = add_money(&ctx.app.db, user_id, prize, &Change::new(Reason::GamePrize))
        .await?
        .unwrap_or(0);
    let how = tr(game.win_how, &[("value", &value)]);
    event
        .edit(win_text(&how, prize))
        .buttons(balance_rows("games.balance_after_win", new_amount))
        .send()
        .await?;
    ctx.enqueue_log_markdown(log_type::OTHER, game_won_log(game, user_id, value, prize))
        .await;
    Ok(())
}

async fn rps_choice(event: CallbackEvent) -> HandlerResult {
    if callback_blocked(&event).await? {
        return Ok(());
    }
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let choice = event
        .data_str()
        .split_once('_')
        .map_or_else(String::new, |(_, key)| key.to_string());
    if !RPS_CHOICES.contains(&choice.as_str()) {
        return Ok(());
    }
    if !take_rps_turn(&ctx, user_id).await {
        notify_session_expired(&event).await?;
        return Ok(());
    }
    set_last_roll(&ctx, user_id).await?;

    let bot_choice = RPS_CHOICES.choose(&mut rand::rng()).copied().unwrap_or("rock");
    let round = |result: &str| {
        tr(
            "games.rps_round",
            &[
                ("user_emoji", &rps_emoji(&choice)),
                ("user_choice", &rps_name(&choice)),
                ("bot_emoji", &rps_emoji(bot_choice)),
                ("bot_choice", &rps_name(bot_choice)),
                ("result", &result),
            ],
        )
    };
    let (prize, result) = if choice == bot_choice {
        (
            RPS_TIE_PRIZE,
            tr("games.rps_tie", &[("prize", &fmt_int_commas(RPS_TIE_PRIZE))]),
        )
    } else if rps_beats(&choice) == bot_choice {
        let prize = pick(&REWARDS);
        (prize, tr("games.rps_win", &[("prize", &fmt_int_commas(prize))]))
    } else {
        event.edit(round(static_text("games.rps_lose"))).send().await?;
        return Ok(());
    };

    let new_amount = add_money(&ctx.app.db, user_id, prize, &Change::new(Reason::GamePrize))
        .await?
        .unwrap_or(0);
    event
        .edit(round(&result))
        .buttons(balance_rows("games.balance_new", new_amount))
        .send()
        .await?;
    ctx.enqueue_log_markdown(
        log_type::OTHER,
        LogText::t(
            "admin_logs.rps_won",
            &[("user_id", &user_id), ("prize", &fmt_int_commas(prize))],
        ),
    )
    .await;
    Ok(())
}
