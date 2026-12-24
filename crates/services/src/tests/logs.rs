use pgb_core::send_queue::Button;
use serde_json::Value;

use super::{World, run};
use crate::LogText;

async fn queued_logs(world: &World) -> Vec<Value> {
    world.ctx.finish_logs().await;
    let app = &world.ctx.app;
    let mut conn = app.redis.get().await.unwrap();
    let key = app.send_queue.key();
    let (jobs, _): (Vec<String>, i64) = redis::pipe()
        .lrange(&key, 0, -1)
        .del(&key)
        .query_async(&mut conn)
        .await
        .unwrap();
    jobs.iter()
        .map(|job| serde_json::from_str(job).unwrap())
        .collect()
}

#[test]
fn a_log_names_the_user_only_when_it_has_a_channel() {
    run(|world| async move {
        let user_id = world.user(0).await;
        world
            .sql(&format!(
                "UPDATE user SET number = '+989123456789' WHERE id = {user_id}"
            ))
            .await;
        world
            .sql(
                "INSERT INTO log_channels (log_type, destination_type, chat_id, is_active) \
                 VALUES ('test_named', 'channel', -100, 1)",
            )
            .await;
        queued_logs(world).await;

        let line = format!("User: `{user_id}`");
        let log = LogText::new(line.clone(), line.clone()).about(user_id);
        let rows = vec![vec![Button::callback("ok", b"no_action")]];
        for log_type in ["test_named", "test_silent"] {
            world
                .ctx
                .enqueue_log_markdown_with_buttons(log_type, log.clone(), rows.clone())
                .await;
        }

        let jobs = queued_logs(world).await;
        let message = |log_type: &str| {
            let job = jobs.iter().find(|job| job["log_type"] == log_type).unwrap();
            assert_eq!(job["kwargs"]["parse_mode"], "md");
            assert_eq!(job["kwargs"]["buttons"][0][0]["text"], "ok");
            job["kwargs"]["message"].as_str().unwrap().to_string()
        };
        assert_eq!(jobs.len(), 2);
        assert_eq!(
            message("test_named"),
            format!("User: \u{200E}+98912•••6789 (`{user_id}`)\u{200E}")
        );
        assert_eq!(message("test_silent"), line);
    });
}
