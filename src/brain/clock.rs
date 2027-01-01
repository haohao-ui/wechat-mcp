//! A fresh clock reading for each model attempt, outside the immutable role snapshot.
use std::time::{SystemTime, UNIX_EPOCH};

// Fixed byte width, including the Chinese weekday, so assembly can budget for it.
pub(super) const SLOT: &str = "YYYY-MM-DD 星期几 HH:MM:SS UTC+hh:mm";
pub(super) const RULE: &str = "runtime_clock 是生成时专机当地的日期、星期、时间和 UTC 偏移。以它判断今天和明天，不推测对方时区。";

pub(crate) fn now() -> Option<String> {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    local_time(seconds.try_into().ok()?)
}

fn local_time(seconds: libc::time_t) -> Option<String> {
    let mut out = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: localtime_r writes into caller-owned storage on success.
    let tm = unsafe {
        if libc::localtime_r(&seconds, out.as_mut_ptr()).is_null() {
            return None;
        }
        out.assume_init()
    };
    let day = ["日", "一", "二", "三", "四", "五", "六"].get(tm.tm_wday as usize)?;
    let minutes = tm.tm_gmtoff / 60;
    let sign = if minutes < 0 { '-' } else { '+' };
    Some(format!(
        "{:04}-{:02}-{:02} 星期{} {:02}:{:02}:{:02} UTC{}{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        day,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec,
        sign,
        minutes.abs() / 60,
        minutes.abs() % 60
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_includes_offset_and_weekday() {
        let value = now().unwrap();
        assert!(value.contains(" 星期") && value.contains(" UTC"));
        assert_eq!(value.len(), SLOT.len());
        assert_ne!(local_time(1672531200), local_time(1672531201));
    }
}
