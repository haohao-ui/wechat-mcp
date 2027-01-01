//! Prices never become prose in the prompt. Parse only explicit sales columns
//! and use integer cents for both the unit price and extended amount.
use super::*;
use regex::Regex;
use std::sync::LazyLock;

#[derive(Serialize, Deserialize, Debug)]
pub(super) struct Price {
    pub sku: String,
    pub tiers: Vec<(u64, u64, String)>,
    pub until: String,
    pub currency: String,
}
fn cents(s: &str) -> Result<u64> {
    let s = s.trim().trim_start_matches(['¥', '￥']);
    let (units, dec) = s.split_once('.').unwrap_or((s, ""));
    require(
        !units.is_empty()
            && dec.len() <= 2
            && units.bytes().chain(dec.bytes()).all(|b| b.is_ascii_digit()),
        INVALID,
    )?;
    let value = format!("{units}{dec:0<2}")
        .parse::<u64>()
        .map_err(|_| Error(INVALID))?;
    require(value > 0 && value <= 100_000_000_000, INVALID)?;
    Ok(value)
}
fn column(mut n: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (n % 26) as u8) as char);
        if n < 26 {
            return s;
        }
        n = n / 26 - 1;
    }
}
fn date(s: &str) -> Result<String> {
    if s.is_empty() {
        return Ok(String::new());
    }
    let valid = Regex::new(r"^\d{4}-(0[1-9]|1[012])-(0[1-9]|[12][0-9]|3[01])$").unwrap();
    require(valid.is_match(s), INVALID)?;
    let year = s[..4].parse::<u32>().map_err(|_| Error(INVALID))?;
    let max = match &s[5..7] {
        "02" => {
            if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) {
                29
            } else {
                28
            }
        }
        "04" | "06" | "09" | "11" => 30,
        _ => 31,
    };
    require(s[8..].parse::<u32>().unwrap_or(32) <= max, INVALID)?;
    Ok(s.into())
}
pub(super) fn parse(
    sheet: &str,
    rows: &[Vec<String>],
    offset: (u32, u32),
) -> Result<Option<Vec<Price>>> {
    static TIER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:≥|>=)?([0-9]+)(?:个|件|pcs|\+)(?:单价|价格)?$").unwrap());
    let Some(first) = rows.first() else {
        return Ok(None);
    };
    let h: Vec<_> = first
        .iter()
        .map(|s| {
            s.trim()
                .trim_start_matches('\u{feff}')
                .to_lowercase()
                .replace(' ', "")
        })
        .collect();
    let find = |names: &[&str]| h.iter().position(|s| names.contains(&s.as_str()));
    let mut cols = vec![];
    for (i, name) in h.iter().enumerate() {
        if let Some(cap) = TIER.captures(name) {
            cols.push((cap[1].parse::<u64>().map_err(|_| Error(INVALID))?, i));
        } else if matches!(
            name.as_str(),
            "单价" | "售价" | "销售价" | "price" | "零售价" | "单价(元)" | "单价（元）"
        ) {
            cols.push((1, i));
        }
    }
    if cols.is_empty() {
        require(
            !h.iter().any(|s| {
                ["价", "成本", "折扣", "毛利", "price", "cost", "discount"]
                    .iter()
                    .any(|k| s.contains(k))
            }),
            INVALID,
        )?;
        return Ok(None);
    }
    require(
        !h.iter().enumerate().any(|(i, n)| {
            !cols.iter().any(|(_, j)| *j == i)
                && (n.contains("价")
                    || n.contains("price")
                    || n.contains("折扣")
                    || n.contains("阶梯")
                    || n.contains("区间"))
        }),
        INVALID,
    )?;
    let sku =
        find(&["sku", "型号", "产品型号", "货号", "编码", "商品编码"]).ok_or(Error(INVALID))?;
    let expiry = find(&[
        "有效期至",
        "有效期",
        "截止日期",
        "到期日",
        "validuntil",
        "expires",
    ]);
    let currency = find(&["币种", "货币", "currency"]);
    require(
        !h.iter().any(|n| {
            [
                "起订量",
                "最低数量",
                "起订",
                "moq",
                "生效日",
                "客户等级",
                "客户名称",
                "客户编号",
            ]
            .iter()
            .any(|k| n.contains(k))
        }),
        INVALID,
    )?;
    cols.sort_unstable();
    require(
        cols[0].0 > 0 && cols.windows(2).all(|w| w[0].0 != w[1].0),
        INVALID,
    )?;
    let mut prices = vec![];
    for (i, row) in rows.iter().enumerate().skip(1) {
        if row.iter().all(|v| v.trim().is_empty()) {
            continue;
        }
        let cell = |j: usize| row.get(j).map(|v| v.trim()).ok_or(Error(INVALID));
        let code = cell(sku)?.to_ascii_uppercase();
        require(
            (2..=48).contains(&code.len())
                && code
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
            INVALID,
        )?;
        let until = match expiry {
            Some(j) => {
                require(!cell(j)?.is_empty(), INVALID)?;
                date(cell(j)?)?
            }
            None => String::new(),
        };
        let unit = match currency {
            Some(j) => cell(j)?.to_ascii_uppercase(),
            None => "CNY".to_owned(),
        };
        let unit = match unit.as_str() {
            "人民币" | "RMB" | "CNY" | "元" => "元",
            "USD" | "美元" => "美元",
            "EUR" | "欧元" => "欧元",
            _ => return Err(Error(INVALID)),
        };
        let mut tiers = vec![];
        for &(min, j) in &cols {
            let raw = cell(j)?;
            require(unit == "元" || !raw.contains(['¥', '￥']), INVALID)?;
            tiers.push((
                min,
                cents(raw)?,
                format!(
                    "{}!{}{}",
                    sheet,
                    column(j + offset.1 as usize),
                    i + 1 + offset.0 as usize
                ),
            ));
        }
        prices.push(Price {
            sku: code,
            tiers,
            until,
            currency: unit.into(),
        });
    }
    Ok(Some(prices))
}
pub(super) fn today() -> String {
    crate::brain::clock::now()
        .and_then(|v| v.get(..10).map(str::to_owned))
        .unwrap_or_default()
}
fn money(n: u64) -> String {
    format!("{}.{:02}", n / 100, n % 100)
}
pub(super) fn quote(p: &Price, qty: u64) -> Option<(String, String)> {
    if !p.until.is_empty() && (today().is_empty() || p.until < today()) {
        return None;
    }
    let (_, unit, loc) = p.tiers.iter().rev().find(|t| t.0 <= qty)?;
    let total = unit.checked_mul(qty)?;
    Some((
        format!(
            "{}，数量 {}，单价 {}{}，合计 {}{}。",
            p.sku,
            qty,
            money(*unit),
            p.currency,
            money(total),
            p.currency
        ),
        loc.clone(),
    ))
}
pub(super) fn asking(text: &str) -> bool {
    [
        "价格",
        "报价",
        "多少钱",
        "单价",
        "总价",
        "合计",
        "总共",
        "多钱",
        "怎么卖",
        "多少元",
        "怎么报价",
        "几块",
        "价钱",
        "price",
        "quote",
        "how much",
    ]
    .iter()
    .any(|s| text.to_lowercase().contains(s))
}
// Only a narrow quantity + price question can inherit a product. New
// descriptions, conditions and quotations must never borrow the last SKU.
pub(super) fn follow_up(text: &str) -> bool {
    static QUESTION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"^(?:请问)?(?:那|那么)?(?:这款|这个|同款|它)?(?:采购|订购|买|要|订|拿|换成|改成)?",
        r"[1-9][0-9]{0,6}(?:个|件|只|台|套|支|瓶|双|把|条|pcs)(?:的话)?[,、]?",
        r"(?:单价和总价|单价|总价|报价|价格|合计|总共)?(?:是多少|多少|是多少钱|多少钱|怎么卖|怎么报价)?[呢吗呀]?[?。!]*$"
    )).unwrap()
    });
    text.len() <= 200
        && !text.contains(['\r', '\n'])
        && asking(text)
        && QUESTION.is_match(&text.to_ascii_lowercase().replace(' ', ""))
}

// Treat short replies as a continuation only after the caller has verified
// a recent quote. Don't parse arbitrary numbers (model, amount, phone) as units.
pub(super) fn short_quantity(text: &str) -> Option<u64> {
    static SHORT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:数量(?:为|是|:)?([1-9][0-9]{0,6})(?:个|件|只|套|pcs)?|(?:那|换成|改成)?([1-9][0-9]{0,6})(?:个|件|只|套|pcs)呢)[?。!]?$").unwrap()
    });
    if text.len() > 96 {
        return None;
    }
    let input = text.to_ascii_lowercase().replace(' ', "");
    let cap = SHORT.captures(&input)?;
    cap.get(1).or_else(|| cap.get(2))?.as_str().parse().ok()
}

pub(super) fn asks_difference(text: &str) -> bool {
    if text.len() > 220 || text.contains(['\n', '\r']) {
        return false;
    }
    let input = text.replace(' ', "");
    static DIFFERENCE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"^(?:请问|为什么|怎么|为啥|这次|这个|那|刚才|刚刚|之前|现在|的|这个差价|是|比|和|与|还|又|多|少|了|会|更|这么|那么|要|个|件|数量|买|采购|",
        r"单价|价格|报价|价钱|贵|便宜|高|低|不一样|不同|差价|相差|价差|差|涨价|涨|变|增加|加收|额外|什么|多少|原因|费用|收费|怎么算|呢|吗|呀|[0-9]|[,?。!、])+$"
    )).unwrap()
    });
    DIFFERENCE.is_match(&input)
        && [
            "贵",
            "便宜",
            "高",
            "低",
            "不一样",
            "不同",
            "差价",
            "价差",
            "相差",
            "涨",
            "费用",
            "收费",
        ]
        .iter()
        .any(|k| input.contains(k))
}

pub(super) fn difference_matches(text: &str, last: u64, other: Option<u64>) -> bool {
    let mut numbers = text
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty());
    let matches = |n: &str| {
        n.parse::<u64>()
            .is_ok_and(|qty| qty == last || Some(qty) == other)
    };
    numbers.next().is_none_or(matches)
        && numbers.next().is_none_or(matches)
        && numbers.next().is_none()
}

// Compute both prices from this turn's verified row, never from generated prose.
pub(super) fn explain(p: &Price, qty: u64, other: Option<u64>) -> Option<(String, Option<String>)> {
    let tier = |n| p.tiers.iter().rev().find(|t| t.0 <= n);
    let (min, unit, _) = tier(qty)?;
    let mut text = format!(
        "{} 按采购数量计价。{} 个对应 {} 个起的档位，单价 {}{}。",
        p.sku,
        qty,
        min,
        money(*unit),
        p.currency
    );
    let mut location = None;
    if let Some(n) = other.filter(|n| *n != qty) {
        let (base, price, loc) = tier(n)?;
        location = Some(loc.clone());
        text.push_str(&format!(
            "{} 个对应 {} 个起的档位，单价 {}{}。",
            n,
            base,
            money(*price),
            p.currency
        ));
        if unit == price {
            text.push_str("两次单价相同。");
        } else {
            text.push_str(&format!(
                "每个相差 {}{}，差额来自数量阶梯。",
                money(unit.abs_diff(*price)),
                p.currency
            ));
        }
    }
    text.push_str("报价表未列明其他费用。");
    Some((text, location))
}

pub(super) fn quantity(text: &str, sku: &str) -> Option<u64> {
    static QTY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?:^|[^0-9.,\-])([1-9][0-9]{0,6})\s*(?:个|件|只|台|套|支|PCS|箱|份|瓶|双|把|条)",
        )
        .unwrap()
    });
    let input = text.to_ascii_uppercase().replacen(sku, " ", 1);
    let cap = QTY.captures(&input)?;
    let before = cap.get(1)?;
    let extra = format!("{}{}", &input[..before.start()], &input[before.end()..]);
    if extra.bytes().any(|b| b.is_ascii_digit())
        || [
            "折",
            "不含税",
            "含税",
            "包邮",
            "含运费",
            "运费",
            "减",
            "打折",
            "调价",
            "人民币以外",
            "箱",
            "优惠",
            "美元",
            "美金",
            "欧元",
            "打包",
            "退款",
            "改单",
        ]
        .iter()
        .any(|s| text.contains(s))
    {
        return None;
    }
    cap[1].parse().ok()
}
