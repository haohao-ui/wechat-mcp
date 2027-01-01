//! Built-in local capabilities that need no external account or configuration:
//! calculator (deterministic arithmetic), local date/time, and human handoff.
use super::{Error, Result, Skill, require};
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) fn skills() -> [Skill; 3] {
    [
        Skill::builtin(
            "calculator",
            "calc",
            &["计算", "算一下", "算一算", "计算器"],
        ),
        Skill::builtin(
            "datetime",
            "datetime",
            &[
                "今天几号",
                "今天日期",
                "现在几点",
                "现在时间",
                "今天星期几",
                "星期几",
                "当前时间",
            ],
        ),
        Skill::builtin(
            "human-handoff",
            "handoff",
            &[
                "转人工",
                "人工客服",
                "人工服务",
                "找人工",
                "联系人工",
                "投诉",
            ],
        ),
    ]
}

pub(super) fn builtin(s: &Skill) -> bool {
    skills().iter().any(|v| v.digest == s.digest)
}

/// Explicit command argument, e.g. 「计算 13.8*100」; a bare keyword does not match.
pub(super) fn argument<'a>(s: &Skill, text: &'a str) -> Option<&'a str> {
    s.triggers.iter().find_map(|prefix| {
        let tail = text.trim_start().strip_prefix(prefix)?;
        if !tail.starts_with([' ', '：', ':', '　']) {
            return None;
        }
        let arg = tail.trim_start_matches([' ', '：', ':', '　']).trim_end();
        (!arg.is_empty()).then_some(arg)
    })
}

fn normalize(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            '×' | 'x' | 'X' => '*',
            '÷' => '/',
            '（' => '(',
            '）' => ')',
            '＋' => '+',
            '－' => '-',
            other => other,
        })
        .collect()
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

impl Parser {
    fn skip_ws(&mut self) {
        while matches!(self.chars.get(self.pos), Some(c) if c.is_whitespace()) {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<char> {
        self.skip_ws();
        self.chars.get(self.pos).copied()
    }

    fn expr(&mut self) -> Result<f64> {
        let mut value = self.term()?;
        loop {
            match self.peek() {
                Some('+') => {
                    self.pos += 1;
                    value += self.term()?;
                }
                Some('-') => {
                    self.pos += 1;
                    value -= self.term()?;
                }
                _ => break,
            }
        }
        Ok(value)
    }

    fn term(&mut self) -> Result<f64> {
        let mut value = self.factor()?;
        loop {
            match self.peek() {
                Some('*') => {
                    self.pos += 1;
                    value *= self.factor()?;
                }
                Some('/') => {
                    self.pos += 1;
                    let divisor = self.factor()?;
                    require(divisor != 0.0, "divide_by_zero")?;
                    value /= divisor;
                }
                _ => break,
            }
        }
        Ok(value)
    }

    fn factor(&mut self) -> Result<f64> {
        self.skip_ws();
        let mut sign = 1.0;
        loop {
            match self.peek() {
                Some('+') => self.pos += 1,
                Some('-') => {
                    self.pos += 1;
                    sign = -sign;
                }
                _ => break,
            }
        }
        let mut value = sign * self.primary()?;
        while self.peek() == Some('%') {
            self.pos += 1;
            value /= 100.0;
        }
        Ok(value)
    }

    fn primary(&mut self) -> Result<f64> {
        match self.peek().ok_or(Error("invalid_expression"))? {
            '(' => {
                self.pos += 1;
                let value = self.expr()?;
                require(self.peek() == Some(')'), "invalid_expression")?;
                self.pos += 1;
                Ok(value)
            }
            c if c.is_ascii_digit() || c == '.' => {
                let start = self.pos;
                let mut dots = 0;
                while let Some(c) = self.chars.get(self.pos).copied() {
                    if c.is_ascii_digit() {
                        self.pos += 1;
                    } else if c == '.' {
                        dots += 1;
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                let raw: String = self.chars[start..self.pos].iter().collect();
                require(
                    dots <= 1 && raw.chars().any(|c| c.is_ascii_digit()),
                    "invalid_expression",
                )?;
                raw.parse::<f64>().map_err(|_| Error("invalid_expression"))
            }
            _ => Err(Error("invalid_expression")),
        }
    }
}

fn eval(expr: &str) -> Result<f64> {
    require(
        !expr.is_empty() && expr.chars().count() <= 120,
        "invalid_expression",
    )?;
    require(!expr.contains(['\r', '\n']), "invalid_expression")?;
    let mut parser = Parser {
        chars: expr.chars().collect(),
        pos: 0,
    };
    let value = parser.expr()?;
    require(parser.peek().is_none(), "invalid_expression")?;
    require(value.is_finite(), "invalid_expression")?;
    Ok(value)
}

fn format_number(value: f64) -> String {
    let rounded = (value * 1_000_000.0).round() / 1_000_000.0;
    if rounded == 0.0 {
        return "0".into();
    }
    if rounded.fract() == 0.0 && rounded.abs() < 9_007_199_254_740_992.0 {
        return format!("{}", rounded as i64);
    }
    let mut s = format!("{:.6}", rounded);
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    s
}

pub(super) fn calculator_reply(s: &Skill, text: &str) -> String {
    let Some(raw) = argument(s, text) else {
        return "请发送「计算 算式」，例如：计算 13.8*100-12.47*100。".into();
    };
    let expr = normalize(raw);
    match eval(&expr) {
        Ok(value) => format!("计算结果：{} = {}", expr, format_number(value)),
        Err(Error("divide_by_zero")) => "无法计算：除数不能为 0。".into(),
        Err(_) => "请发送「计算 算式」，仅支持数字、+ - * / × ÷、括号和百分比，例如：计算 13.8*100-12.47*100。".into(),
    }
}

fn local_text(seconds: libc::time_t) -> Option<String> {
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
        "今天是 {:04}-{:02}-{:02} 星期{}，现在时间 {:02}:{:02}（UTC{}{:02}:{:02}）。",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        day,
        tm.tm_hour,
        tm.tm_min,
        sign,
        minutes.abs() / 60,
        minutes.abs() % 60
    ))
}

pub(super) fn datetime_reply() -> String {
    let formatted = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| libc::time_t::try_from(d.as_secs()).ok())
        .and_then(local_text);
    formatted.unwrap_or_else(|| "暂时无法读取本机时间，请稍后再试。".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calculator_handles_arithmetic_and_rejects_junk() {
        assert_eq!(format_number(eval("13.8*100-12.47*100").unwrap()), "133");
        assert_eq!(format_number(eval("(1+2)*3").unwrap()), "9");
        assert_eq!(format_number(eval("100*15%").unwrap()), "15");
        assert_eq!(
            format_number(eval(&normalize("12.47×500")).unwrap()),
            "6235"
        );
        assert_eq!(format_number(eval("-2+1.5").unwrap()), "-0.5");
        assert!(eval("1/0").is_err());
        assert!(eval("__import__('os')").is_err());
        assert!(eval("1+").is_err());
        assert!(eval("").is_err());
        assert_eq!(eval("1\n+1").unwrap_err().0, "invalid_expression");
    }

    #[test]
    fn datetime_text_has_weekday_and_offset() {
        let text = local_text(1672531200).unwrap();
        assert!(text.contains("星期") && text.contains("UTC") && text.contains("现在时间"));
    }
}
