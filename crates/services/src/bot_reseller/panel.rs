use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Duration;

use pgb_domain::models::BotResellerUser;
use pgb_panel::PanelResult;
use pgb_panel::client::GetUsersParams;
use pgb_panel::models::{BulkUsersSelection, UserResponse};

use crate::Ctx;
use crate::panels::Panel;
use crate::panels::auth::with_auth_retry;

pub const BATCH_SIZE: usize = 500;
pub const BATCH_SPREAD_SECONDS: f64 = 45.0;
pub const MAX_BATCH_PAUSE_SECONDS: f64 = 10.0;

pub fn traffic_counter(user: &UserResponse) -> i64 {
    let lifetime = user.lifetime_used_traffic.unwrap_or(0);
    let used = user.used_traffic;
    if lifetime >= used && lifetime > 0 {
        lifetime
    } else {
        used
    }
}

fn sorted_unique(ids: &[i64]) -> Vec<i64> {
    ids.iter().copied().collect::<BTreeSet<_>>().into_iter().collect()
}

pub async fn fetch_users(
    ctx: &Ctx,
    panel: &mut Panel,
    ids: &[i64],
    spread: bool,
) -> (HashMap<i64, UserResponse>, HashSet<i64>) {
    let ids = sorted_unique(ids);
    let batches: Vec<&[i64]> = ids.chunks(BATCH_SIZE).collect();
    let pause = if spread && batches.len() > 1 {
        MAX_BATCH_PAUSE_SECONDS.min(BATCH_SPREAD_SECONDS / batches.len() as f64)
    } else {
        0.0
    };
    let mut found = HashMap::new();
    let mut failed = HashSet::new();
    for (index, batch) in batches.into_iter().enumerate() {
        if index > 0 && pause > 0.0 {
            tokio::time::sleep(Duration::from_secs_f64(pause)).await;
        }
        let result = with_auth_retry(ctx, panel, |client| {
            let params = GetUsersParams {
                ids: Some(batch.to_vec()),
                limit: Some(batch.len() as i64),
                load_sub: Some(false),
                ..GetUsersParams::default()
            };
            async move { client.get_users(&params).await }
        })
        .await;
        match result {
            Ok(resp) => {
                for user in resp.users {
                    found.insert(user.id, user);
                }
            }
            Err(_) => failed.extend(batch.iter().copied()),
        }
    }
    (found, failed)
}

// Panels on SQLite reuse the id of a deleted user, so an id alone does not prove ownership.
pub fn is_same_user(user: &BotResellerUser, panel_user: &UserResponse) -> bool {
    panel_user.username.eq_ignore_ascii_case(&user.username)
}

pub async fn keep_live_users(
    ctx: &Ctx,
    panel: &mut Panel,
    users: Vec<BotResellerUser>,
) -> anyhow::Result<Vec<BotResellerUser>> {
    let ids: Vec<i64> = users.iter().map(|user| user.panel_user_id).collect();
    let (found, failed) = fetch_users(ctx, panel, &ids, false).await;
    if !failed.is_empty() {
        anyhow::bail!(
            "could not read {} bot reseller users from panel code={}",
            failed.len(),
            panel.code()
        );
    }
    Ok(users
        .into_iter()
        .filter(|user| {
            found
                .get(&user.panel_user_id)
                .is_some_and(|panel_user| is_same_user(user, panel_user))
        })
        .collect())
}

pub async fn bulk_set_enabled(
    ctx: &Ctx,
    panel: &mut Panel,
    panel_user_ids: &[i64],
    enabled: bool,
) -> PanelResult<()> {
    let ids = sorted_unique(panel_user_ids);
    for chunk in ids.chunks(BATCH_SIZE) {
        with_auth_retry(ctx, panel, |client| {
            let selection = BulkUsersSelection::ids(chunk.to_vec());
            async move {
                if enabled {
                    client.pasarguard()?.bulk_enable_users(&selection).await.map(drop)
                } else {
                    client
                        .pasarguard()?
                        .bulk_disable_users(&selection)
                        .await
                        .map(drop)
                }
            }
        })
        .await?;
    }
    Ok(())
}
