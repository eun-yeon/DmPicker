//! 이 PC 시간대의 날짜, 1970년 1월 1일부터 센 날 수로 다룸

/// (년, 월, 일)
pub type Date = (i32, u32, u32);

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
    (year + era * 400 + (month <= 2) as i32, month as u32, (day - (153 * m + 2) / 5 + 1) as u32)
}

/// 0이 일요일
pub fn weekday(n: i32) -> usize {
    (n + 4).rem_euclid(7) as usize
}

pub const WEEKDAYS: [&str; 7] = ["일", "월", "화", "수", "목", "금", "토"];

/// "오늘", "어제", "12월 20일", "2025년 12월 20일"
pub fn short(n: i32, today: i32) -> String {
    let (y, m, d) = date(n);
    match today - n {
        0 => "오늘".into(),
        1 => "어제".into(),
        _ if y == date(today).0 => format!("{m}월 {d}일"),
        _ => format!("{y}년 {m}월 {d}일"),
    }
}

/// 요일까지, 다른 해는 글이 길어서 뺌
pub fn name(n: i32, today: i32) -> String {
    let short = short(n, today);
    if today - n > 1 && date(n).0 == date(today).0 { format!("{short} {}요일", WEEKDAYS[weekday(n)]) } else { short }
}
