# pgb-bot

The Telegram bot: update loop, handler router, middlewares, conversation state and the bot modules.
`run(ctx, shutdown)` is started by the `pasarguardbot` binary.

## Writing a module

A module is a `setup` function that registers its handlers, listed in `plugins::registry::modules()`:

```rust
pub fn setup(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_message(MessageFilter::new().pattern(r"/ping$").incoming().from_users(admins), ping)?;
    kenzo.on_callback(CallbackFilter::new().data("back_to_games"), back_to_games)?;
    Ok(())
}

async fn ping(event: MessageEvent) -> HandlerResult {
    event.reply("pong").await?;
    stop_propagation()
}
```

- Modules load in `(order, name)` order. A required module that fails stops the bot, an optional one is skipped.
- Patterns are anchored at the start and open at the end.
- Every matching handler runs in registration order until one returns `stop_propagation()`. An error is logged
  and the next handler still runs.
- Messages are sent in the bot's own markdown unless `.html()` or `.plain()` is used. An edit without
  `.buttons(..)` removes the keyboard.

## Middlewares

They run before every module, lower priority first: error_boundary (0), logging (5), admin_context (10),
maintenance (20, callbacks only), ban_check (30), language (32), channel_join (35), antiflood (40).
A middleware returns `StopPipeline` to drop the update.

## State

`crate::state` keeps the conversation step and data of every user in Redis, with the keys and encoding of the
Python version, so users can go on with an open conversation after a switch.
