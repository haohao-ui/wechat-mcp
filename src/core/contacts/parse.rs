use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrLine {
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileFields {
    pub category: String,
    pub wechat_id: Option<String>,
    pub nickname: String,
    pub remark: Option<String>,
    pub region: Option<String>,
    pub source: Option<String>,
    pub added_on: Option<String>,
    pub common_groups: Option<i64>,
    pub enterprise: Option<String>,
    pub real_name: Option<String>,
    pub tags: Vec<String>,
    pub friend_permission: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileParse {
    pub fields: ProfileFields,
    pub missing: Vec<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManagerRow {
    pub row_y: f64,
    pub name: Option<String>,
    pub remark: Option<String>,
    pub tags: Vec<String>,
    pub permission: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManagerColumns {
    pub name_x: f64,
    pub remark_x: f64,
    pub tags_x: f64,
    pub permission_x: f64,
}

fn strip_prefix_and_colon<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    if let Some(rest) = text.strip_prefix(prefix) {
        let rest = rest.trim_start();
        let rest = if let Some(stripped) = rest.strip_prefix('：') {
            stripped.trim_start()
        } else if let Some(stripped) = rest.strip_prefix(':') {
            stripped.trim_start()
        } else {
            rest
        };
        Some(rest)
    } else {
        None
    }
}

fn is_valid_date(s: &str) -> bool {
    if s.len() != 10 {
        return false;
    }
    let bytes = s.as_bytes();
    bytes[0..4].iter().all(|b| b.is_ascii_digit())
        && bytes[4] == b'-'
        && bytes[5..7].iter().all(|b| b.is_ascii_digit())
        && bytes[7] == b'-'
        && bytes[8..10].iter().all(|b| b.is_ascii_digit())
}

fn parse_digits(s: &str) -> Option<i64> {
    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    digits.parse::<i64>().ok()
}

/// 资料卡名字后面紧跟性别/企业图标，识别时常被读成末尾的一个符号（实测 2026-11-08：`_`、`＆`、`&`、`£`、`：`、空格）。
/// 只去掉末尾的这类符号；名字中间的符号、成对括号的右半边都保留。
pub fn strip_name_icon_suffix(text: &str) -> String {
    const ICON_MISREADS: &[char] = &[
        '_', '＿', '＆', '&', '£', '￡', '：', ':', '，', ',', '、', '。', '♂', '♀', '·', '•', ' ',
        '\u{3000}',
    ];
    let mut s = text.trim().to_string();
    while let Some(last) = s.chars().last() {
        if ICON_MISREADS.contains(&last) && s.chars().count() > 1 {
            s.pop();
        } else {
            break;
        }
    }
    s.trim_end().to_string()
}

pub fn parse_profile(lines: &[OcrLine], category: &str) -> ProfileParse {
    let mut wechat_id = None;
    let mut remark = None;
    let mut region = None;
    let mut source = None;
    let mut added_on = None;
    let mut common_groups = None;
    let mut enterprise = None;
    let mut real_name = None;
    let mut friend_permission = None;

    let prefixes = [
        ("微信号", "wechat_id"),
        ("地区", "region"),
        ("备注", "remark"),
        ("来源", "source"),
        ("添加时间", "added_on"),
        ("共同群聊", "common_groups"),
        ("企业", "enterprise"),
        ("实名", "real_name"),
        ("朋友权限", "friend_permission"),
    ];

    let mut used_line_indices = std::collections::HashSet::new();

    // 1. 查找已知字段及其值（同一行或同行右侧）
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.text.trim();
        if trimmed == "添加备注名" {
            used_line_indices.insert(idx);
            continue;
        }

        // 字段名只出现在一行的最左边：同一行（y±6）左侧还有别的文字时，这一段是值，不是字段名
        // （例如 "来源 | 企业微信" 中的"企业微信"不能被当成字段"企业"）。
        let has_left_peer = lines
            .iter()
            .enumerate()
            .any(|(p_idx, peer)| p_idx != idx && (peer.y - line.y).abs() <= 6.0 && peer.x < line.x);
        if has_left_peer {
            continue;
        }

        for (prefix, field) in &prefixes {
            if let Some(val_str) = strip_prefix_and_colon(trimmed, prefix) {
                used_line_indices.insert(idx);
                let value_text = if !val_str.is_empty() {
                    val_str.to_string()
                } else {
                    // 在同一行右侧（容差 y±6.0，x > line.x）查找值
                    let mut peer_val = None;
                    for (p_idx, peer) in lines.iter().enumerate() {
                        if p_idx != idx
                            && (peer.y - line.y).abs() <= 6.0
                            && peer.x > line.x
                            && !used_line_indices.contains(&p_idx)
                        {
                            peer_val = Some((p_idx, peer.text.trim().to_string()));
                            break;
                        }
                    }
                    if let Some((p_idx, text)) = peer_val {
                        used_line_indices.insert(p_idx);
                        text
                    } else {
                        String::new()
                    }
                };

                let value_clean = value_text.trim();
                if value_clean.is_empty() {
                    continue;
                }

                match *field {
                    "wechat_id" => {
                        wechat_id = Some(value_clean.to_string());
                    }
                    "region" => {
                        region = Some(value_clean.to_string());
                    }
                    "remark" => {
                        if value_clean != "添加备注名" {
                            remark = Some(value_clean.to_string());
                        }
                    }
                    "source" => {
                        source = Some(value_clean.to_string());
                    }
                    "added_on" => {
                        if is_valid_date(value_clean) {
                            added_on = Some(value_clean.to_string());
                        }
                    }
                    "common_groups" => {
                        if let Some(n) = parse_digits(value_clean) {
                            common_groups = Some(n);
                        }
                    }
                    "enterprise" => {
                        enterprise = Some(value_clean.to_string());
                    }
                    "real_name" => {
                        real_name = Some(value_clean.to_string());
                    }
                    "friend_permission" => {
                        friend_permission = Some(value_clean.to_string());
                    }
                    _ => {}
                }
                break;
            }
        }
    }

    // 2. 昵称：取资料卡区域最上方一行（y 最小、x ≥ 500）
    let mut nickname_candidates: Vec<&OcrLine> = lines
        .iter()
        .enumerate()
        .filter(|(idx, l)| {
            if used_line_indices.contains(idx) {
                return false;
            }
            if l.x < 500.0 {
                return false;
            }
            let trimmed = l.text.trim();
            if trimmed.is_empty() || trimmed == "添加备注名" {
                return false;
            }
            for (p, _) in &prefixes {
                if trimmed.starts_with(p) {
                    return false;
                }
            }
            true
        })
        .map(|(_, l)| l)
        .collect();

    nickname_candidates.sort_by(|a, b| a.y.partial_cmp(&b.y).unwrap_or(std::cmp::Ordering::Equal));
    let nickname = nickname_candidates
        .first()
        .map(|l| strip_name_icon_suffix(&l.text))
        .unwrap_or_default();

    let mut missing = Vec::new();
    if wechat_id.is_none() {
        missing.push("wechat_id");
    }
    if nickname.is_empty() {
        missing.push("nickname");
    }

    ProfileParse {
        fields: ProfileFields {
            category: category.to_string(),
            wechat_id,
            nickname,
            remark,
            region,
            source,
            added_on,
            common_groups,
            enterprise,
            real_name,
            tags: Vec::new(),
            friend_permission,
        },
        missing,
    }
}

pub fn parse_manager_page(
    lines: &[OcrLine],
    first_row_y: f64,
    row_h: f64,
    rows: usize,
    columns: &ManagerColumns,
) -> Vec<ManagerRow> {
    let mut result = Vec::with_capacity(rows);

    for i in 0..rows {
        let target_y = first_row_y + i as f64 * row_h;
        let row_lines: Vec<&OcrLine> = lines
            .iter()
            .filter(|l| (l.y - target_y).abs() <= row_h / 2.0)
            .collect();

        let mut name = None;
        let mut remark = None;
        let mut tags = Vec::new();
        let mut permission = None;

        for l in row_lines {
            let d_name = (l.x - columns.name_x).abs();
            let d_remark = (l.x - columns.remark_x).abs();
            let d_tags = (l.x - columns.tags_x).abs();
            let d_perm = (l.x - columns.permission_x).abs();

            let min_d = d_name.min(d_remark).min(d_tags).min(d_perm);
            if (min_d - d_name).abs() < 1e-6 {
                let t = l.text.trim();
                if !t.is_empty() {
                    name = Some(t.to_string());
                }
            } else if (min_d - d_remark).abs() < 1e-6 {
                let t = l.text.trim();
                if !t.is_empty() && t != "添加备注名" {
                    remark = Some(t.to_string());
                }
            } else if (min_d - d_tags).abs() < 1e-6 {
                let t = l.text.trim();
                for part in t.split(&[',', '，', ';', '；'][..]) {
                    let part_trim = part.trim();
                    if !part_trim.is_empty() {
                        tags.push(part_trim.to_string());
                    }
                }
            } else {
                let t = l.text.trim();
                if !t.is_empty() {
                    permission = Some(t.to_string());
                }
            }
        }

        result.push(ManagerRow {
            row_y: target_y,
            name,
            remark,
            tags,
            permission,
        });
    }

    result
}

pub(crate) fn levenshtein(a: &[char], b: &[char]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0; b.len() + 1];
    for (i, &ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cost = if ca == cb { 0 } else { 1 };
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        prev.clone_from_slice(&curr);
    }
    prev[b.len()]
}

/// 分组类别："new_friends" | "official" | "work" | "personal" | "group"
pub fn group_title_category(text: &str) -> Option<&'static str> {
    let mut cjk = String::new();
    let mut ascii = String::new();
    let mut has_ascii_alpha = false;

    for c in text.chars() {
        if ('\u{4e00}'..='\u{9fff}').contains(&c) {
            cjk.push(c);
        } else if c.is_ascii_alphanumeric() {
            if c.is_ascii_alphabetic() {
                has_ascii_alpha = true;
            }
            ascii.push(c.to_ascii_lowercase());
        }
    }

    if has_ascii_alpha {
        // 英文分组名可能被 OCR 截断（"Official Accounts and S..."），所以用前缀匹配；
        // 顺序很重要：wecomcontacts 含 contacts，必须先判 work。
        if ascii.starts_with("officialaccounts") || ascii.starts_with("officialaccount") {
            Some("official")
        } else if ascii.starts_with("wecomcontacts")
            || ascii.starts_with("wecomcontact")
            || ascii.starts_with("enterprisecontacts")
        {
            Some("work")
        } else if ascii.starts_with("groupchats")
            || ascii.starts_with("groupchat")
            || ascii == "groups"
            || ascii == "group"
        {
            Some("group")
        } else if ascii == "contacts" || ascii == "contact" {
            Some("personal")
        } else {
            None
        }
    } else {
        let cjk_chars: Vec<char> = cjk.chars().collect();
        if cjk_chars.is_empty() {
            return None;
        }

        const CHINESE_CANDIDATES: &[(&str, &str)] = &[
            ("新的朋友", "new_friends"),
            ("公众号服务号", "official"),
            ("企业微信联系人", "work"),
            ("联系人", "personal"),
            ("群聊", "group"),
        ];

        let mut best_match: Option<(&'static str, usize)> = None;
        let mut tie = false;

        for &(target, cat) in CHINESE_CANDIDATES {
            let target_chars: Vec<char> = target.chars().collect();
            let target_len = target_chars.len();
            let dist = levenshtein(&cjk_chars, &target_chars);

            // 词条长度 <=3（联系人、群聊）只接受距离 0；
            // 长度 4–5（新的朋友）接受距离 <=1；
            // 长度 >=6（公众号服务号、企业微信联系人）接受距离 <=2。
            let acceptable = if target_len <= 3 {
                dist == 0
            } else if target_len <= 5 {
                dist <= 1
            } else {
                dist <= 2
            };

            if acceptable {
                match best_match {
                    None => {
                        best_match = Some((cat, dist));
                        tie = false;
                    }
                    Some((_, best_dist)) => {
                        if dist < best_dist {
                            best_match = Some((cat, dist));
                            tie = false;
                        } else if dist == best_dist {
                            tie = true;
                        }
                    }
                }
            }
        }

        if tie {
            None
        } else {
            best_match.map(|(cat, _)| cat)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GroupHeader {
    pub category: &'static str,
    pub count: Option<u32>, // 同一行右侧（x>250、|dy|<=6）的纯数字，或标题文本末尾的数字；没有就是 None
    pub x: f64,
    pub y: f64, // 原样取 OcrLine.y（文字框上沿），不做换算
}

/// 一屏识别结果里的分组标题（含 new_friends），只认 x < 115 的行，按 y 升序
pub fn find_group_headers(lines: &[OcrLine]) -> Vec<GroupHeader> {
    let mut headers = Vec::new();

    for line in lines {
        if line.x >= 115.0 {
            continue;
        }

        let cat = match group_title_category(&line.text) {
            Some(cat) => cat,
            None => continue,
        };

        let mut count = None;

        // 检查右侧同行 (y 容差 ±6.0, x > 250.0) 是否有纯数字
        for peer in lines {
            if (peer.y - line.y).abs() <= 6.0 && peer.x > 250.0 {
                let peer_trim = peer.text.trim();
                if let Ok(c) = peer_trim.parse::<u32>() {
                    count = Some(c);
                    break;
                }
            }
        }

        // 如果同行右侧未找到，尝试从自身文本末尾提取数字 (如 "(33)" 或 " 33")
        if count.is_none() {
            let trimmed = line
                .text
                .trim()
                .trim_end_matches(|c: char| c == ')' || c == '）' || c == ']' || c == '】');
            let mut num_str = String::new();
            for c in trimmed.chars().rev() {
                if c.is_ascii_digit() {
                    num_str.push(c);
                } else {
                    break;
                }
            }
            if !num_str.is_empty() {
                let s: String = num_str.chars().rev().collect();
                if let Ok(c) = s.parse::<u32>() {
                    count = Some(c);
                }
            }
        }

        headers.push(GroupHeader {
            category: cat,
            count,
            x: line.x,
            y: line.y,
        });
    }

    headers.sort_by(|a, b| a.y.partial_cmp(&b.y).unwrap_or(std::cmp::Ordering::Equal));
    headers
}

/// 这一行是不是「通讯录管理」按钮（x >= 110 且 y < 90，汉字部分与「通讯录管理」编辑距离 <= 1）
pub fn is_manager_button(line: &OcrLine) -> bool {
    if line.x < 110.0 || line.y >= 90.0 {
        return false;
    }
    let cjk_chars: Vec<char> = line
        .text
        .chars()
        .filter(|c| ('\u{4e00}'..='\u{9fff}').contains(c))
        .collect();
    if cjk_chars.is_empty() {
        return false;
    }
    let target_chars: Vec<char> = "通讯录管理".chars().collect();
    let dist = levenshtein(&cjk_chars, &target_chars);
    dist <= 1
}

pub fn parse_group_headers(lines: &[OcrLine]) -> Vec<(String, u32, f64)> {
    find_group_headers(lines)
        .into_iter()
        .filter(|h| h.category != "new_friends")
        .map(|h| (h.category.to_string(), h.count.unwrap_or(0), h.y))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 实机 2026-11-08：名字后的图标被识别成末尾符号，聊天联系人因此没接上带微信号的资料、列表名字多出符号
    #[test]
    fn test_strip_name_icon_suffix() {
        for (raw, want) in [
            ("示例客户甲_", "示例客户甲"),
            ("示例员工＆", "示例员工"),
            ("abc de &", "abc de"),
            ("示例名字£", "示例名字"),
            ("示例经理名字：", "示例经理名字"),
            ("示例跨境经理名字，", "示例跨境经理名字"),
            ("示例名 ", "示例名"),
            ("abcdef._&", "abcdef."),
            ("(示例）名字", "(示例）名字"),
            ("「ab 示例」", "「ab 示例」"),
            ("示例|名字", "示例|名字"),
            ("_", "_"),
        ] {
            assert_eq!(strip_name_icon_suffix(raw), want, "{raw}");
        }
    }

    fn line(text: &str, x: f64, y: f64, w: f64, h: f64) -> OcrLine {
        OcrLine {
            text: text.to_string(),
            x,
            y,
            w,
            h,
        }
    }

    #[test]
    fn test_profile_label_value_split() {
        let lines = vec![
            line("测试甲", 520.0, 70.0, 80.0, 24.0),
            line("微信号：wxid_t1", 500.0, 110.0, 140.0, 18.0),
            line("地区中国 测试省", 500.0, 140.0, 120.0, 18.0),
            line("备注", 431.0, 200.0, 40.0, 18.0),
            line("甲备注", 504.0, 202.0, 60.0, 18.0),
            line("来源通过搜索手机号添加", 500.0, 240.0, 180.0, 18.0),
            line("添加时间2023-06-08", 500.0, 270.0, 160.0, 18.0),
            line("共同群聊1个", 500.0, 300.0, 100.0, 18.0),
        ];

        let parsed = parse_profile(&lines, "personal");
        assert_eq!(parsed.fields.category, "personal");
        assert_eq!(parsed.fields.nickname, "测试甲");
        assert_eq!(parsed.fields.wechat_id.as_deref(), Some("wxid_t1"));
        assert_eq!(parsed.fields.region.as_deref(), Some("中国 测试省"));
        assert_eq!(parsed.fields.remark.as_deref(), Some("甲备注"));
        assert_eq!(parsed.fields.source.as_deref(), Some("通过搜索手机号添加"));
        assert_eq!(parsed.fields.added_on.as_deref(), Some("2023-06-08"));
        assert_eq!(parsed.fields.common_groups, Some(1));
    }

    #[test]
    fn test_profile_remark_placeholder_is_none() {
        let lines = vec![
            line("测试甲", 520.0, 70.0, 80.0, 24.0),
            line("微信号：wxid_t1", 500.0, 110.0, 140.0, 18.0),
            line("添加备注名", 500.0, 160.0, 80.0, 18.0),
        ];

        let parsed = parse_profile(&lines, "personal");
        assert_eq!(parsed.fields.remark, None);
    }

    #[test]
    fn test_official_profile_wechat_id_gh() {
        let lines = vec![
            line("官方测试服务号", 520.0, 70.0, 120.0, 24.0),
            line("微信号gh_abc123", 500.0, 110.0, 150.0, 18.0),
            line("这是一段公众号简介", 500.0, 150.0, 200.0, 18.0),
        ];

        let parsed = parse_profile(&lines, "official");
        assert_eq!(parsed.fields.category, "official");
        assert_eq!(parsed.fields.nickname, "官方测试服务号");
        assert_eq!(parsed.fields.wechat_id.as_deref(), Some("gh_abc123"));
        assert!(parsed.missing.is_empty() || !parsed.missing.contains(&"wechat_id"));
    }

    #[test]
    fn test_work_profile_has_no_wechat_id() {
        let lines = vec![
            line("张三@某某科技", 520.0, 70.0, 120.0, 24.0),
            line("企业", 431.0, 220.0, 40.0, 18.0),
            line("某某科技有限公司", 504.0, 220.0, 140.0, 18.0),
            line("实名：张三", 431.0, 250.0, 80.0, 18.0),
        ];

        let parsed = parse_profile(&lines, "work");
        assert_eq!(parsed.fields.category, "work");
        assert_eq!(parsed.fields.nickname, "张三@某某科技");
        assert_eq!(parsed.fields.wechat_id, None);
        assert_eq!(
            parsed.fields.enterprise.as_deref(),
            Some("某某科技有限公司")
        );
        assert_eq!(parsed.fields.real_name.as_deref(), Some("张三"));
        assert!(parsed.missing.contains(&"wechat_id"));
    }

    #[test]
    fn test_profile_nickname_is_top_large_line() {
        let lines = vec![
            line("左侧列表联系人", 120.0, 50.0, 100.0, 20.0),
            line("大字昵称", 520.0, 80.0, 90.0, 28.0),
            line("微信号：wxid_abc", 500.0, 120.0, 120.0, 18.0),
            line("地区：中国", 500.0, 150.0, 100.0, 18.0),
        ];

        let parsed = parse_profile(&lines, "personal");
        assert_eq!(parsed.fields.nickname, "大字昵称");
    }

    #[test]
    fn test_manager_page_assigns_by_geometry_with_missing_row() {
        let cols = ManagerColumns {
            name_x: 300.0,
            remark_x: 385.0,
            tags_x: 500.0,
            permission_x: 620.0,
        };
        let mut lines = Vec::new();
        for i in 0..10 {
            if i == 2 || i == 7 {
                continue;
            }
            let row_y = 96.0 + i as f64 * 48.0;
            lines.push(line(&format!("名字_{}", i + 1), 300.0, row_y, 60.0, 20.0));
        }

        let rows = parse_manager_page(&lines, 96.0, 48.0, 10, &cols);
        assert_eq!(rows.len(), 10);
        assert_eq!(rows[2].name, None);
        assert_eq!(rows[7].name, None);
        assert_eq!(rows[0].name.as_deref(), Some("名字_1"));
        assert_eq!(rows[1].name.as_deref(), Some("名字_2"));
        assert_eq!(rows[3].name.as_deref(), Some("名字_4"));
        assert_eq!(rows[9].name.as_deref(), Some("名字_10"));
        assert!((rows[2].row_y - 192.0).abs() < 1e-3);
    }

    #[test]
    fn test_manager_columns_split() {
        let cols = ManagerColumns {
            name_x: 300.0,
            remark_x: 385.0,
            tags_x: 500.0,
            permission_x: 620.0,
        };
        let row_y = 96.0;
        let lines = vec![
            line("张三", 300.0, row_y, 40.0, 20.0),
            line("老张", 385.0, row_y, 40.0, 20.0),
            line("客户, VIP", 500.0, row_y, 80.0, 20.0),
            line("仅聊天", 620.0, row_y, 50.0, 20.0),
        ];

        let rows = parse_manager_page(&lines, 96.0, 48.0, 1, &cols);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.name.as_deref(), Some("张三"));
        assert_eq!(row.remark.as_deref(), Some("老张"));
        assert_eq!(row.tags, vec!["客户".to_string(), "VIP".to_string()]);
        assert_eq!(row.permission.as_deref(), Some("仅聊天"));
    }

    /// 识别结果里值行排在字段名行前面时（真实 OCR 顺序不保证），值"企业微信"不能被当成字段"企业"。
    #[test]
    fn test_value_starting_with_label_word_is_not_a_label() {
        let lines = vec![
            line("企业微信", 505.0, 340.0, 59.0, 14.0),
            line("来源", 430.0, 341.0, 28.0, 14.0),
            line("测试企业有限公司", 506.0, 369.0, 137.0, 15.0),
            line("企业", 430.0, 367.0, 30.0, 15.0),
        ];
        let parsed = parse_profile(&lines, "work");
        assert_eq!(parsed.fields.source.as_deref(), Some("企业微信"));
        assert_eq!(
            parsed.fields.enterprise.as_deref(),
            Some("测试企业有限公司")
        );
    }

    /// 实机 2026-11-19：微信客户端切英文后分组名变成
    /// "Official Accounts and S..."（OCR 截断）/ "Wecom Contacts" / "Contacts" / "Group Chats"，
    /// 旧解析器只认中文汉字，导致换号后同步「没有读到通讯录分组」。
    #[test]
    fn test_group_headers_english_ui() {
        let lines = vec![
            line("> Official Accounts and S...", 76.0, 113.0, 200.0, 15.0),
            line("143", 272.0, 116.0, 20.0, 10.0),
            line("> Wecom Contacts", 76.0, 149.0, 140.0, 15.0),
            line("56", 272.0, 152.0, 18.0, 10.0),
            line("> Contacts", 76.0, 185.0, 90.0, 15.0),
            line("223", 272.0, 188.0, 22.0, 10.0),
            line("> Group Chats", 76.0, 221.0, 100.0, 15.0),
            line("12", 272.0, 224.0, 16.0, 10.0),
        ];
        let headers = parse_group_headers(&lines);
        let cats: Vec<&str> = headers.iter().map(|h| h.0.as_str()).collect();
        assert_eq!(
            cats,
            vec!["official", "work", "personal", "group"],
            "{headers:?}"
        );
        // 「Wecom Contacts」不能被当成 Contacts（顺序依赖）
        assert_eq!(headers[2].1, 223);
    }

    /// 联系人名字里含"联系人""群聊"等字样时不能被当成分组标题。
    #[test]
    fn test_contact_named_like_group_is_not_a_header() {
        let lines = vec![
            line("> 公众号、服务号", 77.0, 113.0, 119.0, 15.0),
            line("33", 272.0, 116.0, 14.0, 10.0),
            line("群聊小助手", 133.0, 266.0, 80.0, 15.0),
            line("我的联系人管家", 133.0, 320.0, 90.0, 15.0),
            line("联系人", 76.0, 186.0, 62.0, 15.0),
            line("22", 272.0, 188.0, 15.0, 10.0),
        ];
        let headers = parse_group_headers(&lines);
        assert_eq!(
            headers,
            vec![
                ("official".to_string(), 33, 113.0),
                ("personal".to_string(), 22, 186.0)
            ]
        );
    }

    #[test]
    fn test_group_headers_counts() {
        let lines = vec![
            line("▶ 公众号、服务号", 100.0, 113.0, 120.0, 20.0),
            line("33", 272.0, 113.0, 25.0, 20.0),
            line("▼ 企业微信联系人", 100.0, 149.0, 130.0, 20.0),
            line("14", 272.0, 149.0, 25.0, 20.0),
            line("联系人", 100.0, 185.0, 80.0, 20.0),
            line("22", 272.0, 185.0, 25.0, 20.0),
        ];

        let headers = parse_group_headers(&lines);
        assert_eq!(headers.len(), 3);
        assert_eq!(headers[0].0, "official");
        assert_eq!(headers[0].1, 33);
        assert!((headers[0].2 - 113.0).abs() < 1e-3);

        assert_eq!(headers[1].0, "work");
        assert_eq!(headers[1].1, 14);
        assert!((headers[1].2 - 149.0).abs() < 1e-3);

        assert_eq!(headers[2].0, "personal");
        assert_eq!(headers[2].1, 22);
        assert!((headers[2].2 - 185.0).abs() < 1e-3);
    }

    #[test]
    fn test_group_title_category_real_reads() {
        // 真机收起与展开状态各种读法
        assert_eq!(group_title_category("新的朋友"), Some("new_friends"));
        assert_eq!(group_title_category("〉新的朋友"), Some("new_friends"));
        assert_eq!(group_title_category("〉 公众号、服务号"), Some("official"));
        assert_eq!(group_title_category(">公众号、服务号"), Some("official"));
        assert_eq!(group_title_category("公众号、服务号"), Some("official"));
        assert_eq!(group_title_category("〉企业微信联系人"), Some("work"));
        assert_eq!(group_title_category("＞企业微信联系人"), Some("work"));
        assert_eq!(group_title_category("企业微信联秋"), Some("work"));
        assert_eq!(group_title_category("微信联系人"), Some("work"));
        assert_eq!(group_title_category("〉联系人"), Some("personal"));
        assert_eq!(group_title_category("♥联系人"), Some("personal"));
        assert_eq!(group_title_category("联系人"), Some("personal"));
        assert_eq!(group_title_category("群聊"), Some("group"));

        // 英文界面
        assert_eq!(
            group_title_category("> Official Accounts and S..."),
            Some("official")
        );
        assert_eq!(group_title_category("> Wecom Contacts"), Some("work"));
        assert_eq!(group_title_category("> Contacts"), Some("personal"));
        assert_eq!(group_title_category("> Group Chats"), Some("group"));
    }

    #[test]
    fn test_group_title_category_rejects_lookalikes() {
        let rejects = [
            "联系人小王",
            "张三联系人",
            "群聊助手",
            "企业微信",
            "公众号",
            "A",
            "☆",
            "TUMAI",
            "我E",
            "通讯录管理",
            "",
        ];
        for s in rejects {
            assert_eq!(group_title_category(s), None, "Should reject '{s}'");
        }
    }

    #[test]
    fn test_find_group_headers_collapsed_screen() {
        let lines = vec![
            line("2 通讯录管理", 130.0, 59.0, 90.0, 18.0),
            line("〉新的朋友", 80.0, 114.0, 80.0, 18.0),
            line("〉 公众号、服务号", 79.0, 149.0, 120.0, 18.0),
            line("143", 268.0, 150.0, 25.0, 16.0),
            line("〉企业微信联系人", 79.0, 186.0, 130.0, 18.0),
            line("56", 271.0, 187.0, 20.0, 16.0),
            line("〉联系人", 79.0, 221.0, 70.0, 18.0),
            line("223", 265.0, 222.0, 25.0, 16.0),
        ];

        let headers = find_group_headers(&lines);
        assert_eq!(headers.len(), 4);
        assert_eq!(
            headers[0],
            GroupHeader {
                category: "new_friends",
                count: None,
                x: 80.0,
                y: 114.0,
            }
        );
        assert_eq!(
            headers[1],
            GroupHeader {
                category: "official",
                count: Some(143),
                x: 79.0,
                y: 149.0,
            }
        );
        assert_eq!(
            headers[2],
            GroupHeader {
                category: "work",
                count: Some(56),
                x: 79.0,
                y: 186.0,
            }
        );
        assert_eq!(
            headers[3],
            GroupHeader {
                category: "personal",
                count: Some(223),
                x: 79.0,
                y: 221.0,
            }
        );
    }

    #[test]
    fn test_find_group_headers_sticky_and_expanded() {
        // 吸顶屏
        let sticky_lines = vec![
            line("联系人", 93.0, 62.0, 60.0, 18.0),
            line("223", 265.0, 65.0, 25.0, 16.0),
            line("张三", 133.0, 100.0, 50.0, 18.0),
            line("李四", 133.0, 130.0, 50.0, 18.0),
            line("B", 96.0, 160.0, 15.0, 18.0),
        ];
        let headers = find_group_headers(&sticky_lines);
        assert_eq!(
            headers,
            vec![GroupHeader {
                category: "personal",
                count: Some(223),
                x: 93.0,
                y: 62.0,
            }]
        );

        // 展开企业微信屏
        let expanded_lines = vec![
            line("企业微信联秋", 93.0, 184.0, 130.0, 18.0),
            line("56", 271.0, 188.0, 20.0, 16.0),
            line("王五@某某科技", 133.0, 220.0, 100.0, 18.0),
        ];
        let headers = find_group_headers(&expanded_lines);
        assert_eq!(
            headers,
            vec![GroupHeader {
                category: "work",
                count: Some(56),
                x: 93.0,
                y: 184.0,
            }]
        );
    }

    #[test]
    fn test_find_group_headers_ignores_names_column() {
        let lines = vec![
            line("联系人", 133.0, 100.0, 60.0, 18.0),
            line("企业微信联系人", 135.0, 140.0, 120.0, 18.0),
        ];
        let headers = find_group_headers(&lines);
        assert!(headers.is_empty(), "Should ignore headers at x >= 115");
    }

    #[test]
    fn test_is_manager_button_variants() {
        assert!(is_manager_button(&line(
            "2 通讯录管理",
            131.0,
            59.0,
            90.0,
            18.0
        )));
        assert!(is_manager_button(&line(
            "O9 通讯录管理",
            131.0,
            59.0,
            90.0,
            18.0
        )));
        assert!(is_manager_button(&line(
            "8通讯录管理",
            131.0,
            59.0,
            90.0,
            18.0
        )));

        // x < 110.0 为假
        assert!(!is_manager_button(&line(
            "2 通讯录管理",
            79.0,
            59.0,
            90.0,
            18.0
        )));

        // y >= 90.0 为假
        assert!(!is_manager_button(&line(
            "2 通讯录管理",
            131.0,
            300.0,
            90.0,
            18.0
        )));
    }

    #[test]
    fn test_group_title_tolerates_observed_device_reads() {
        // 专用机 2026-11-20 实读：收起箭头读成全角＞、展开箭头读成♥、“新的朋友”漏读“的”
        assert_eq!(group_title_category("＞新朋友"), Some("new_friends"));
        assert_eq!(group_title_category("♥企业微信联系人"), Some("work"));
        assert_eq!(group_title_category("＞联系人"), Some("personal"));
        assert_eq!(group_title_category("＞公众号、服务号"), Some("official"));
    }
}
