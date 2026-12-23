const G_DAYS_IN_MONTH: [i64; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
const J_DAYS_IN_MONTH: [i64; 12] = [31, 31, 31, 31, 31, 31, 30, 30, 30, 30, 30, 29];

pub fn gregorian_to_jalali(gyear: i64, gmonth: i64, gday: i64) -> (i64, i64, i64) {
    let gy = gyear - 1600;
    let gm = gmonth - 1;
    let mut j_day_no =
        365 * gy + (gy + 3).div_euclid(4) - (gy + 99).div_euclid(100) + (gy + 399).div_euclid(400) + gday
            - 1
            - 79;
    for days in G_DAYS_IN_MONTH.iter().take(gm.max(0) as usize) {
        j_day_no += days;
    }
    if gm > 1 && ((gy.rem_euclid(4) == 0 && gy.rem_euclid(100) != 0) || gy.rem_euclid(400) == 0) {
        j_day_no += 1;
    }
    let j_np = j_day_no.div_euclid(12053);
    j_day_no = j_day_no.rem_euclid(12053);
    let mut jy = 979 + 33 * j_np + 4 * j_day_no.div_euclid(1461);
    j_day_no = j_day_no.rem_euclid(1461);
    if j_day_no >= 366 {
        j_day_no -= 1;
        jy += j_day_no.div_euclid(365);
        j_day_no = j_day_no.rem_euclid(365);
    }
    let mut month_index: i64 = 10;
    for (i, days) in J_DAYS_IN_MONTH.iter().take(11).enumerate() {
        if j_day_no < *days {
            month_index = i as i64 - 1;
            break;
        }
        j_day_no -= days;
    }
    (jy, month_index + 2, j_day_no + 1)
}

pub fn jalali_to_gregorian(jyear: i64, jmonth: i64, jday: i64) -> (i64, i64, i64) {
    let jy = jyear - 979;
    let mut g_day_no =
        365 * jy + jy.div_euclid(33) * 8 + (jy.rem_euclid(33) + 3).div_euclid(4) + jday - 1 + 79;
    for days in J_DAYS_IN_MONTH.iter().take((jmonth - 1).max(0) as usize) {
        g_day_no += days;
    }
    let mut gy = 1600 + 400 * g_day_no.div_euclid(146097);
    g_day_no = g_day_no.rem_euclid(146097);
    let mut leap = true;
    if g_day_no >= 36525 {
        g_day_no -= 1;
        gy += 100 * g_day_no.div_euclid(36524);
        g_day_no = g_day_no.rem_euclid(36524);
        if g_day_no >= 365 {
            g_day_no += 1;
        } else {
            leap = false;
        }
    }
    gy += 4 * g_day_no.div_euclid(1461);
    g_day_no = g_day_no.rem_euclid(1461);
    if g_day_no >= 366 {
        leap = false;
        g_day_no -= 1;
        gy += g_day_no.div_euclid(365);
        g_day_no = g_day_no.rem_euclid(365);
    }
    let mut i = 0usize;
    loop {
        let len = G_DAYS_IN_MONTH[i] + i64::from(i == 1 && leap);
        if g_day_no < len || i == 11 {
            break;
        }
        g_day_no -= len;
        i += 1;
    }
    (gy, i as i64 + 1, g_day_no + 1)
}

pub fn format_date(year: i64, month: i64, day: i64) -> String {
    format!("{year}/{month:02}/{day:02}")
}
