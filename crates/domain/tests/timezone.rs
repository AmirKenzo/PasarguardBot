use chrono::{DateTime, TimeZone, Utc};
use pgb_core::time::{local_time, set_zone};
use pgb_domain::format::dates::{DateInput, time_date_at, timestamp_to_persian_expiry_at};
use pgb_domain::format::periods::{day_boundaries, day_start, local_ts, period_bounds_at};

const HOUR: i64 = 3600;

fn utc(month: u32, day: u32, hour: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, month, day, hour, 0, 0).unwrap()
}

#[test]
fn dates_and_days_follow_the_configured_zone() {
    set_zone("America/New_York".parse().unwrap());

    let evening = utc(3, 21, 3);
    let input = DateInput::Timestamp(evening.timestamp() as f64);
    let date = time_date_at(Some(input), evening).unwrap();
    assert_eq!(date.mf, "2026/03/20 23:00:00");
    assert_eq!(date.jf, "1404/12/29 23:00:00");
    let expiry = timestamp_to_persian_expiry_at(input, evening).unwrap();
    assert!(expiry.contains("1404/12/29"), "{expiry}");

    assert_eq!(day_start(evening), utc(3, 20, 4).timestamp());
    assert_eq!(
        period_bounds_at("this_month", evening),
        (Some(utc(3, 1, 5).timestamp()), Some(utc(3, 21, 4).timestamp()))
    );

    let hours = |now| -> Vec<i64> {
        let days = day_boundaries(3, now);
        days.windows(2).map(|day| (day[1] - day[0]) / HOUR).collect()
    };
    assert_eq!(hours(utc(3, 9, 12)), [24, 23, 24]);
    assert_eq!(hours(utc(11, 2, 12)), [24, 25, 24]);

    let local = local_time(evening.timestamp()).unwrap().naive_local();
    assert_eq!(local_ts(local), evening.timestamp());
}
