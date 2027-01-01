use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use calamine::Reader;
use quick_xml::{
    escape::{escape, unescape},
    events::Event,
};
use regex::Regex;
use std::{collections::BTreeMap, io::Cursor, ops::Range, sync::LazyLock};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

type Package = BTreeMap<String, Vec<u8>>;
const EXPANDED: usize = 48 * 1024 * 1024;
fn invalid<T>(_: T) -> Error {
    Error(INVALID)
}
fn text(bytes: &[u8]) -> Result<String> {
    crate::brain::documents::text_decode(bytes).map_err(invalid)
}
pub(super) fn unpack(bytes: &[u8]) -> Result<Package> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(invalid)?;
    require(archive.len() <= 2048, LIMIT)?;
    let mut parts = Package::new();
    let mut remaining = EXPANDED;
    for i in 0..archive.len() {
        let file = archive.by_index(i).map_err(invalid)?;
        let name = file.name().map_err(invalid)?.into_owned();
        let lower = name.to_ascii_lowercase();
        require(
            file.enclosed_name().is_some()
                && !file.is_symlink()
                && !name.contains('\\')
                && !name.split('/').any(|s| s == "..")
                && !lower.contains("vbaproject")
                && !lower.contains("/activex/")
                && !lower.contains("/embeddings/")
                && !lower.contains("/externallinks/"),
            INVALID,
        )?;
        if file.is_dir() {
            continue;
        }
        require(file.size() <= remaining as u64, LIMIT)?;
        let mut data = Vec::new();
        file.take(remaining as u64 + 1)
            .read_to_end(&mut data)
            .map_err(invalid)?;
        remaining = remaining.checked_sub(data.len()).ok_or(Error(LIMIT))?;
        if lower.ends_with(".rels") {
            let mut reader = quick_xml::Reader::from_reader(data.as_slice());
            loop {
                match reader.read_event().map_err(invalid)? {
                    Event::Start(tag) | Event::Empty(tag) => {
                        for attr in tag.attributes() {
                            let attr = attr.map_err(invalid)?;
                            if attr
                                .key
                                .local_name()
                                .as_ref()
                                .eq_ignore_ascii_case("TargetMode")
                            {
                                let mode = attr
                                    .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                    .map_err(invalid)?;
                                require(mode.eq_ignore_ascii_case("Internal"), INVALID)?;
                            }
                        }
                    }
                    Event::DocType(_) => return Err(Error(INVALID)),
                    Event::Eof => break,
                    _ => (),
                }
            }
        }
        require(parts.insert(name, data).is_none(), INVALID)?;
    }
    Ok(parts)
}
fn pack(parts: Package) -> Result<Vec<u8>> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in parts {
        zip.start_file(name, SimpleFileOptions::default())
            .map_err(invalid)?;
        zip.write_all(&data)?;
    }
    Ok(zip.finish().map_err(invalid)?.into_inner())
}

pub(super) fn preview(bytes: &[u8], ext: &str) -> Result<Value> {
    let data = match ext {
        "txt" | "md" | "csv" | "tsv" | "json" | "xml" => text(bytes)?,
        "pdf" | "jpg" | "jpeg" | "png" | "webp" => {
            return Ok(json!({"binary":STANDARD.encode(bytes)}));
        }
        "docx" => {
            let parts = unpack(bytes)?;
            let mut result = String::new();
            let xml = parts.get("word/document.xml").ok_or(Error(INVALID))?;
            groups(xml, true, |_, s| {
                if result.len() < 64000 {
                    result.push_str(s);
                    result.push('\n')
                }
                Ok(())
            })?;
            result
        }
        "xlsx" | "xls" | "ods" => {
            if ext != "xls" || bytes.starts_with(b"PK") {
                unpack(bytes)?;
            }
            let mut book =
                calamine::open_workbook_auto_from_rs(Cursor::new(bytes)).map_err(invalid)?;
            let mut result = String::new();
            for name in book.sheet_names().into_iter().take(12) {
                if result.len() > 64000 {
                    break;
                }
                result.push_str(&format!("【{name}】\n"));
                let sheet = book.worksheet_range(&name).map_err(invalid)?;
                for row in sheet.rows().take(200) {
                    if result.len() > 64000 {
                        break;
                    }
                    for cell in row.iter().take(48) {
                        result.extend(cell.to_string().chars().take(1024));
                        result.push('\t');
                    }
                    result.push('\n');
                }
                if sheet.height() > 200 || sheet.width() > 48 {
                    result.push_str("…\n")
                }
            }
            result
        }
        _ => return Err(Error(INVALID)),
    };
    let mut chars = data.chars();
    let mut sample: String = chars.by_ref().take(16000).collect();
    if chars.next().is_some() {
        sample.push_str("\n…")
    }
    Ok(json!({"text":sample}))
}

// Track decoded text offsets separately from original XML byte offsets. A single
// placeholder may span multiple formatting runs, but never cells or paragraphs.
struct Run {
    xml: Range<usize>,
    plain: Range<usize>,
}
pub(super) fn paragraphs(bytes: &[u8]) -> Result<Vec<String>> {
    let parts = unpack(bytes)?;
    let mut result = Vec::new();
    groups(
        parts.get("word/document.xml").ok_or(Error(INVALID))?,
        true,
        |_, s| {
            if !s.trim().is_empty() {
                result.push(s.to_string());
            }
            require(result.len() <= 50000, LIMIT)
        },
    )?;
    Ok(result)
}

fn groups(xml: &[u8], word: bool, mut visit: impl FnMut(&[Run], &str) -> Result<()>) -> Result<()> {
    let mut reader = quick_xml::Reader::from_reader(xml);
    let mut runs = Vec::new();
    let mut plain = String::new();
    let mut start = None;
    let mut active = false;
    loop {
        let pos = reader.buffer_position() as usize;
        let event = reader.read_event().map_err(invalid)?;
        let group = |n: &str| {
            if word {
                n == "p"
            } else {
                n == "si" || n == "is"
            }
        };
        match event {
            Event::Start(tag) if group(tag.local_name().as_ref()) => {
                require(!active, INVALID)?;
                active = true;
            }
            Event::Start(tag) if active && tag.local_name().as_ref() == "t" => {
                start = Some(reader.buffer_position() as usize);
            }
            Event::End(tag) if active && tag.local_name().as_ref() == "t" => {
                let range = start.take().ok_or(Error(INVALID))?..pos;
                let s = std::str::from_utf8(&xml[range.clone()]).map_err(invalid)?;
                let offset = plain.len();
                plain.push_str(&unescape(s).map_err(invalid)?);
                runs.push(Run {
                    xml: range,
                    plain: offset..plain.len(),
                });
            }
            Event::End(tag) if group(tag.local_name().as_ref()) => {
                visit(&runs, &plain)?;
                runs.clear();
                plain.clear();
                active = false;
            }
            Event::DocType(_) | Event::CData(_) => return Err(Error(INVALID)),
            Event::Eof => break,
            _ => (),
        }
    }
    require(!active, INVALID)
}

#[derive(Default)]
struct Template<'a> {
    values: Option<&'a Value>,
    names: Vec<String>,
    added: usize,
}
impl Template<'_> {
    fn edits(&mut self, s: &str) -> Result<Vec<(Range<usize>, String)>> {
        static TOKEN: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\{\{([^{}\r\n]{1,80})\}\}").unwrap());
        let mut edits = Vec::new();
        let mut last = 0;
        for cap in TOKEN.captures_iter(s) {
            let span = cap.get(0).unwrap().range();
            let name = cap[1].trim();
            require(
                !name.is_empty() && !s[last..span.start].contains("{{"),
                FIELDS,
            )?;
            last = span.end;
            if !self.names.iter().any(|key| key == name) {
                require(self.names.len() < 64, LIMIT)?;
                self.names.push(name.to_owned());
            }
            if let Some(values) = self.values {
                let val = values
                    .get(name)
                    .and_then(Value::as_str)
                    .ok_or(Error(FIELDS))?;
                require(
                    !val.trim().is_empty()
                        && val.len() <= 4096
                        && !val.chars().any(char::is_control),
                    FIELDS,
                )?;
                self.added += val.len();
                require(self.added <= 1024 * 1024, LIMIT)?;
                edits.push((span, val.to_string()));
            }
        }
        require(!s[last..].contains("{{"), FIELDS)?;
        Ok(edits)
    }
    fn render(&mut self, bytes: &[u8], ext: &str) -> Result<Vec<u8>> {
        if matches!(ext, "txt" | "md") {
            let mut s = text(bytes)?;
            for (range, val) in self.edits(&s)?.into_iter().rev() {
                s.replace_range(range, &val)
            }
            return Ok(s.into_bytes());
        }
        require(matches!(ext, "xlsx" | "docx"), INVALID)?;
        let word = ext == "docx";
        let mut parts = unpack(bytes)?;
        require(
            parts.contains_key("[Content_Types].xml")
                && parts.contains_key(if word {
                    "word/document.xml"
                } else {
                    "xl/workbook.xml"
                }),
            INVALID,
        )?;
        for (name, xml) in &mut parts {
            let selected = if word {
                name == "word/document.xml"
                    || name.starts_with("word/header")
                    || name.starts_with("word/footer")
            } else {
                name == "xl/sharedStrings.xml" || name.starts_with("xl/worksheets/")
            };
            if !selected || !name.ends_with(".xml") {
                continue;
            }
            let mut output = Vec::new();
            let mut copied = 0;
            groups(xml, word, |runs, plain| {
                let edits = self.edits(plain)?;
                if edits.is_empty() {
                    return Ok(());
                }
                for run in runs {
                    let mut value = plain[run.plain.clone()].to_owned();
                    let mut changed = false;
                    for (span, val) in edits.iter().rev() {
                        if span.end <= run.plain.start || span.start >= run.plain.end {
                            continue;
                        }
                        let a = span.start.saturating_sub(run.plain.start);
                        let b = span.end.min(run.plain.end) - run.plain.start;
                        value.replace_range(
                            a..b,
                            if span.start < run.plain.start {
                                ""
                            } else {
                                val
                            },
                        );
                        changed = true;
                    }
                    if changed {
                        output.extend_from_slice(&xml[copied..run.xml.start]);
                        output.extend_from_slice(escape(&value).as_bytes());
                        copied = run.xml.end;
                    }
                }
                Ok(())
            })?;
            if copied > 0 {
                output.extend_from_slice(&xml[copied..]);
                *xml = output
            }
        }
        if self.values.is_some() {
            pack(parts)
        } else {
            Ok(Vec::new())
        }
    }
}
pub(super) fn fields(bytes: &[u8], ext: &str) -> Result<Vec<String>> {
    let mut template = Template::default();
    template.render(bytes, ext)?;
    require(!template.names.is_empty(), FIELDS)?;
    Ok(template.names)
}
pub(super) fn fill(bytes: &[u8], ext: &str, values: &Value) -> Result<Vec<u8>> {
    let mut template = Template {
        values: Some(values),
        ..Default::default()
    };
    let out = template.render(bytes, ext)?;
    require(
        !template.names.is_empty()
            && values
                .as_object()
                .is_some_and(|v| v.len() == template.names.len()),
        FIELDS,
    )?;
    Ok(out)
}

pub(super) fn order(table: &str, ext: &str) -> Result<Vec<u8>> {
    require(table.len() <= 256 * 1024, LIMIT)?;
    let rows: Vec<Vec<String>> = if table.contains('\t') {
        table
            .lines()
            .map(|s| {
                s.trim_end_matches('\r')
                    .split('\t')
                    .map(str::to_owned)
                    .collect()
            })
            .collect()
    } else {
        require(table.matches('"').count() % 2 == 0, "workspace_table")?;
        crate::brain::documents::parse_csv_simple(table)
    };
    require(
        (2..=2001).contains(&rows.len())
            && (2..=64).contains(&rows[0].len())
            && rows.iter().all(|r| {
                r.len() == rows[0].len()
                    && r.iter().any(|s| !s.trim().is_empty())
                    && r.iter().all(|s| {
                        s.len() <= 8192
                            && !s.chars().any(|c| c.is_control() && c != '\n' && c != '\r')
                    })
            }),
        "workspace_table",
    )?;
    if ext == "xlsx" {
        return workbook(&rows);
    }
    require(matches!(ext, "csv" | "tsv"), INVALID)?;
    let sep = if ext == "csv" { ',' } else { '\t' };
    let mut data = String::from("\u{feff}");
    for row in rows {
        for (col, s) in row.iter().enumerate() {
            if col > 0 {
                data.push(sep)
            }
            if sep == ',' {
                data.push('"')
            }
            if s.trim_start().starts_with(['=', '+', '-', '@']) && !number(&s) {
                data.push('\'')
            }
            if sep == ',' {
                data.push_str(&s.replace('"', "\"\""));
                data.push('"')
            } else {
                require(!s.contains(['\n', '\r']), "workspace_table")?;
                data.push_str(&s)
            }
        }
        data.push_str("\r\n");
    }
    Ok(data.into_bytes())
}
fn number(s: &str) -> bool {
    static NUM: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^-?(0|[1-9][0-9]*)(\.[0-9]+)?$").unwrap());
    s.len() <= 15 && NUM.is_match(s)
}
fn workbook(rows: &[Vec<String>]) -> Result<Vec<u8>> {
    let mut xml = String::from(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetViews><sheetView workbookViewId="0"><pane ySplit="1" topLeftCell="A2" state="frozen"/></sheetView></sheetViews><cols><col min="1" max="64" width="22" customWidth="1"/></cols><sheetData>"#,
    );
    for (i, row) in rows.iter().enumerate() {
        xml.push_str(&format!("<row r=\"{}\">", i + 1));
        for (j, s) in row.iter().enumerate() {
            let mut col = String::new();
            if j >= 26 {
                col.push(char::from(b'A' + (j / 26 - 1) as u8))
            }
            col.push(char::from(b'A' + (j % 26) as u8));
            let cell = format!("{col}{}", i + 1);
            if i > 0 && number(s) {
                xml.push_str(&format!(r#"<c r="{cell}"><v>{s}</v></c>"#));
            } else {
                xml.push_str(&format!(
                    r#"<c r="{cell}" t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#,
                    escape(s)
                ));
            }
        }
        xml.push_str("</row>");
    }
    xml.push_str("</sheetData></worksheet>");
    let parts = [
        (
            "[Content_Types].xml",
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#,
        ),
        (
            "_rels/.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
        ),
        (
            "xl/workbook.xml",
            r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="订单" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
        ),
        (
            "xl/_rels/workbook.xml.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
        ),
        ("xl/worksheets/sheet1.xml", &xml),
    ];
    pack(
        parts
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.as_bytes().to_vec()))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workspace_xlsx_order_and_fill_roundtrip() {
        let bytes = order(
            "客户\t货号\t金额\n{{客户名称}}\t001\t19.5\n=1+2\t002\t7",
            "xlsx",
        )
        .unwrap();
        assert_eq!(fields(&bytes, "xlsx").unwrap(), ["客户名称"]);
        let out = fill(&bytes, "xlsx", &json!({"客户名称":"A&B <店>"})).unwrap();
        let mut book = calamine::open_workbook_auto_from_rs(Cursor::new(out)).unwrap();
        let sheet = book.worksheet_range_at(0).unwrap().unwrap();
        assert_eq!(sheet[(1, 0)].to_string(), "A&B <店>");
        assert_eq!(sheet[(1, 1)].to_string(), "001");
        assert_eq!(sheet[(1, 2)], calamine::Data::Float(19.5));
        assert_eq!(sheet[(2, 0)].to_string(), "=1+2");
        assert!(fill(&bytes, "xlsx", &json!({})).is_err());
        assert!(
            preview(&bytes, "xlsx").unwrap()["text"]
                .as_str()
                .unwrap()
                .contains("001")
        );
    }
    #[test]
    fn workspace_rich_text_across_runs_and_word_headers() {
        let mut parts = unpack(&order("产品,数量\nA,2", "xlsx").unwrap()).unwrap();
        let sheet = parts["xl/worksheets/sheet1.xml"].clone();
        parts.insert(
            "xl/sharedStrings.xml".into(),
            "<sst><si><r><t>PI {{客</t></r><r><t>户}} &amp; {{客户}}</t></r></si></sst>"
                .as_bytes()
                .to_vec(),
        );
        let data = pack(parts).unwrap();
        let filled = unpack(&fill(&data, "xlsx", &json!({"客户":"甲"})).unwrap()).unwrap();
        assert_eq!(filled["xl/worksheets/sheet1.xml"], sheet);
        assert_eq!(
            std::str::from_utf8(&filled["xl/sharedStrings.xml"]).unwrap(),
            "<sst><si><r><t>PI 甲</t></r><r><t> &amp; 甲</t></r></si></sst>"
        );
        let word = pack(Package::from([
            ("[Content_Types].xml".into(), b"<Types/>".to_vec()),
            (
                "word/document.xml".into(),
                b"<w:p><w:r><w:t>{{us</w:t></w:r><w:r><w:t>er}}</w:t></w:r></w:p>".to_vec(),
            ),
            (
                "word/header1.xml".into(),
                b"<w:p><w:t>{{id}}</w:t></w:p>".to_vec(),
            ),
        ]))
        .unwrap();
        assert_eq!(fields(&word, "docx").unwrap(), ["user", "id"]);
        let doc = fill(&word, "docx", &json!({"user":"A <B>","id":"PO-1"})).unwrap();
        assert_eq!(preview(&doc, "docx").unwrap()["text"], "A <B>\n");
        assert!(
            std::str::from_utf8(&unpack(&doc).unwrap()["word/header1.xml"])
                .unwrap()
                .contains("PO-1")
        );
    }
    #[test]
    fn workspace_refuses_active_package_content() {
        let mut parts = unpack(&order("A,B\n1,2", "xlsx").unwrap()).unwrap();
        parts.insert("xl/vbaProject.bin".into(), vec![]);
        assert!(unpack(&pack(parts.clone()).unwrap()).is_err());
        parts.remove("xl/vbaProject.bin");
        parts.insert(
            "_rels/.rels".into(),
            br#"<Relationships><Relationship TargetMode="Ext&#101;rnal" /></Relationships>"#
                .to_vec(),
        );
        assert!(unpack(&pack(parts).unwrap()).is_err());
    }

    #[test]
    fn workspace_previews_office_and_local_media() {
        let ods=pack(Package::from([
            ("mimetype".into(),b"application/vnd.oasis.opendocument.spreadsheet".to_vec()),
            ("META-INF/manifest.xml".into(),b"<manifest:manifest/>".to_vec()),
            ("content.xml".into(),br#"<office:document-content><office:body><office:spreadsheet><table:table table:name="stock"><table:table-row><table:table-cell office:value-type="string"><text:p>SKU-01</text:p></table:table-cell></table:table-row></table:table></office:spreadsheet></office:body></office:document-content>"#.to_vec())
        ])).unwrap();
        assert!(
            preview(&ods, "ods").unwrap()["text"]
                .as_str()
                .unwrap()
                .contains("SKU-01")
        );
        let legacy = include_bytes!("../../../../tests/fixtures/sample.xls");
        assert!(
            !preview(legacy, "xls").unwrap()["text"]
                .as_str()
                .unwrap()
                .is_empty()
        );
        for ext in ["pdf", "jpg", "png", "jpeg", "webp"] {
            assert_eq!(preview(b"sample", ext).unwrap()["binary"], "c2FtcGxl");
        }
        for ext in ["txt", "csv", "tsv", "json", "xml", "md"] {
            assert_eq!(preview("样例".as_bytes(), ext).unwrap()["text"], "样例");
        }
    }

    #[test]
    fn workspace_plain_templates_and_exports() {
        for ext in ["txt", "md"] {
            assert_eq!(
                fill(b"{{ a }} {{a}}", ext, &json!({"a":"$1"})).unwrap(),
                b"$1 $1"
            );
            assert!(fill(b"{{x}}", ext, &json!({"x":""})).is_err());
        }
        for format in ["csv", "tsv"] {
            let bytes = order("SKU,price\n\"=SUM(A1,B1)\",12", format).unwrap();
            assert!(text(&bytes).unwrap().contains("'=SUM(A1,B1)"));
        }
        assert!(order("a,b\nc", "xlsx").is_err());
        assert!(order("a,b\n1,2", "../../txt").is_err());
        assert!(fields(b"{{a}}", "pdf").is_err());
        assert!(fields(b"no fields", "md").is_err());
    }
}
