//! 날 수 계산과 Retry-After 읽기

pub(crate) const HOUR: i64 = 60 * 60;
pub(crate) const DAY: i64 = 24 * HOUR;

/// (년, 월, 일)
pub type Date = (i32, u32, u32);

/// 1970년 1월 1일부터 센 날 수
/// 3월을 한 해의 처음으로 보면 윤일이 맨 끝에 와서 달마다 따로 안 따짐
pub fn number((y, m, d): Date) -> i32 {
    let y = if m <= 2 { y - 1 } else { y };
    let (era, m) = (y.div_euclid(400), (m as i32 + 9) % 12);
    let (year, day) = (y.rem_euclid(400), (153 * m + 2) / 5 + d as i32 - 1);
    era * 146_097 + year * 365 + year / 4 - year / 100 + day - 719_468
}

pub fn date(n: i32) -> Date {
    let n = n + 719_468;
    let (era, day) = (n.div_euclid(146_097), n.rem_euclid(146_097));
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let m = (5 * day + 2) / 153;
    let month = if m < 10 { m + 3 } else { m - 9 };
    (
        year + era * 400 + (month <= 2) as i32,
        month as u32,
        (day - (153 * m + 2) / 5 + 1) as u32,
    )
}

/// HTTP-date의 IMF-fixdate 형식을 UTC 초로 읽음
fn parse_http_date(text: &str) -> Option<i64> {
    const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let part = |range: std::ops::Range<usize>| text.get(range)?.parse::<u32>().ok();
    let weekday = WEEKDAYS.into_iter().find(|name| text.starts_with(name))?;
    let month = MONTHS
        .into_iter()
        .position(|name| text.get(8..11) == Some(name))?;
    let (day, year) = (part(5..7)?, part(12..16)?);
    let (hour, minute, second) = (part(17..19)?, part(20..22)?, part(23..25)?);
    // 같은 꼴로 다시 써 보면 자릿수와 구분 글자가 한 번에 확인됨
    let same = format!(
        "{weekday}, {day:02} {} {year:04} {hour:02}:{minute:02}:{second:02} GMT",
        MONTHS[month]
    );
    let ymd = (year as i32, month as u32 + 1, day);
    let days = number(ymd);
    // 2월 31일처럼 없는 날은 다른 날짜로 돌아옴
    if text != same || date(days) != ymd || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    Some(i64::from(days) * DAY + i64::from(hour * 3600 + minute * 60 + second))
}

/// Retry-After를 기한으로 변환, 최대 24시간만 기다림
pub fn retry_after_deadline(value: &str, now: i64) -> Option<i64> {
    let value = value.trim();
    let seconds = if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
        value.bytes().fold(0i64, |n, b| {
            n.saturating_mul(10)
                .saturating_add(i64::from(b - b'0'))
                .min(DAY)
        })
    } else {
        parse_http_date(value)?.saturating_sub(now).clamp(0, DAY)
    };
    Some(now.saturating_add(seconds))
}
