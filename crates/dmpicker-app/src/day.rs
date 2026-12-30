//! 이 PC 시간대의 날짜, 1970년 1월 1일부터 센 날 수로 다룸

pub use dmpicker_update::time::{date, number};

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

/// "12월 20일 일요일"
pub fn full(n: i32) -> String {
    let (_, m, d) = date(n);
    format!("{m}월 {d}일 {}요일", WEEKDAYS[weekday(n)])
}

/// 요일까지, 다른 해는 글이 길어서 뺌
pub fn name(n: i32, today: i32) -> String {
    if today - n > 1 && date(n).0 == date(today).0 { full(n) } else { short(n, today) }
}
