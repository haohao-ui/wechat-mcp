//! Private-chat, opt-in, read-only lookups. Results never enter a tool-calling loop.
use super::{Error, Result, Skill, require};
use reqwest::{Client, Url, redirect::Policy};
use scraper::{Html, Selector};
use serde::Deserialize;
use std::{net::Ipv4Addr, time::Duration};

pub(super) fn skills() -> [Skill; 2] {
    // Dots are outside the imported skill namespace.
    [
        Skill::builtin("browser.read", "browser.read", &["读取网页", "打开网页"]),
        Skill::builtin(
            "web.search",
            "web.search",
            &["网络搜索", "联网搜索", "搜索"],
        ),
    ]
}

pub(super) fn builtin(s: &Skill) -> bool {
    skills().iter().any(|v| v.digest == s.digest)
}
pub(super) fn is_web(op: &str) -> bool {
    matches!(op, "web.search" | "browser.read")
}

pub(super) fn argument<'a>(s: &Skill, text: &'a str) -> Option<&'a str> {
    s.triggers.iter().find_map(|prefix| {
        let tail = text.trim_start().strip_prefix(prefix)?;
        if !tail.starts_with([' ', '：', ':', '　']) {
            return None;
        }
        Some(tail.trim_start_matches([' ', '：', ':', '　']).trim_end())
    })
}

fn page_url(input: &str) -> Result<Url> {
    let url = Url::parse(input).map_err(|_| Error("invalid_url"))?;
    let domain = url.domain().ok_or(Error("invalid_url"))?;
    require(
        input.len() <= 1024
            && !input.contains(char::is_whitespace)
            && !input.contains(['\\', '@'])
            && url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && url.query().is_none()
            && domain.contains('.')
            && !domain.ends_with('.')
            && ![
                ".localhost",
                ".local",
                ".internal",
                ".lan",
                ".home.arpa",
                ".onion",
            ]
            .iter()
            .any(|end| domain.ends_with(end)),
        "invalid_url",
    )?;
    Ok(url)
}

fn search_url(query: &str) -> Result<Url> {
    require(
        (1..=80).contains(&query.chars().count())
            && query
                .chars()
                .all(|c| c.is_alphanumeric() || " -，、。？！?".contains(c))
            && !query
                .split(|c: char| !c.is_numeric())
                .any(|part| part.chars().count() >= 6)
            && !["密码", "验证码", "密钥", "token", "password", "sk-"]
                .iter()
                .any(|s| query.to_lowercase().contains(s)),
        "invalid_query",
    )?;
    let mut url = Url::parse("https://cn.bing.com/search").unwrap();
    url.query_pairs_mut()
        .append_pair("format", "rss")
        .append_pair("q", query);
    Ok(url)
}

// Use only ordinary public IPv4 answers; never let the HTTP client resolve again.
fn public(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_documentation()
        || ip.octets() == [168, 63, 129, 16]
        || a == 0
        || a >= 224
        || (a == 100 && (64..=127).contains(&b))
        || (a == 192 && ((b == 0 && c == 0) || (b == 88 && c == 99)))
        || (a == 198 && matches!(b, 18 | 19)))
}

async fn fetch(url: Url, search: bool, allowed: impl Fn() -> bool) -> Result<String> {
    let domain = url.domain().ok_or(Error("invalid_url"))?;
    let addresses: Vec<_> = tokio::net::lookup_host((domain, 443))
        .await
        .map_err(|_| Error("offline"))?
        .filter(|a| a.is_ipv4())
        .collect();
    require(
        !addresses.is_empty()
            && addresses
                .iter()
                .all(|a| matches!(a.ip(),std::net::IpAddr::V4(ip) if public(ip))),
        "blocked",
    )?;
    let client = Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(Policy::none())
        .resolve_to_addrs(domain, &addresses)
        .timeout(Duration::from_secs(4))
        .user_agent("Wbot/1.0")
        .build()
        .map_err(|_| Error("offline"))?;
    require(allowed(), "revoked")?;
    let mut response = client.get(url).send().await.map_err(|_| Error("offline"))?;
    let mime = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim();
    require(
        response.status().as_u16() == 200
            && if search {
                matches!(mime, "application/rss+xml" | "text/xml" | "application/xml")
            } else {
                mime == "text/html"
            },
        "unavailable",
    )?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error("offline"))? {
        require(bytes.len() + chunk.len() <= 512 * 1024, "too_large")?;
        bytes.extend(chunk);
    }
    String::from_utf8(bytes).map_err(|_| Error("encoding"))
}

fn plain(s: &str, n: usize) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .take(n)
        .collect()
}
fn excerpt(host: &str, html: &str) -> Result<String> {
    let doc = Html::parse_document(html);
    let mut parts = Vec::new();
    for css in ["title", "article p, main p", "body p"] {
        let selector = Selector::parse(css).unwrap();
        let Some(part) = doc.select(&selector).find_map(|p| {
            let content = p
                .descendants()
                .filter_map(|node| {
                    let text = node.value().as_text()?;
                    (!node
                        .ancestors()
                        .filter_map(|a| a.value().as_element())
                        .any(|e| {
                            matches!(
                                e.name(),
                                "style" | "script" | "noscript" | "template" | "nav" | "footer"
                            ) || e.attr("hidden").is_some()
                        }))
                    .then_some(text.text.as_ref())
                })
                .collect::<String>();
            let value = plain(&content, if p.value().name() == "title" { 45 } else { 105 });
            (!value.is_empty()).then_some(value)
        }) else {
            continue;
        };
        parts.push(part);
        if css != "title" {
            break;
        }
    }
    require(!parts.is_empty(), "unavailable")?;
    Ok(format!(
        "网页摘录 · {}\n{}",
        plain(host, 32),
        parts.join("\n")
    ))
}

#[derive(Deserialize)]
struct Feed {
    channel: Channel,
}
#[derive(Deserialize)]
struct Channel {
    item: Vec<Item>,
}
#[derive(Deserialize)]
struct Item {
    title: String,
    link: String,
}
fn results(xml: &str) -> Result<String> {
    let feed: Feed = quick_xml::de::from_str(xml).map_err(|_| Error("unavailable"))?;
    let mut reply = String::from("搜索结果 · Bing");
    for item in feed.channel.item {
        if page_url(&item.link).is_err() {
            continue;
        }
        let title = plain(&item.title, 34);
        let line = format!("\n{title}\n{}", item.link);
        if !title.is_empty() && reply.chars().count() + line.chars().count() <= 200 {
            reply.push_str(&line);
            if reply.lines().count() >= 5 {
                break;
            }
        }
    }
    require(reply.contains('\n'), "unavailable")?;
    Ok(reply)
}

pub(super) async fn reply(s: &Skill, arg: &str, allowed: impl Fn() -> bool) -> Result<String> {
    let search = s.operation == "web.search";
    let url = if search {
        search_url(arg)
    } else {
        page_url(arg)
    };
    let Ok(url) = url else {
        return Ok(if search {
            "请发「搜索 关键词」，仅填写公开信息。"
        } else {
            "请发「读取网页 https://…」，使用无参数的公开网页。"
        }
        .to_owned());
    };
    let domain = url.domain().unwrap().to_owned();
    let result = tokio::time::timeout(Duration::from_secs(5), fetch(url, search, allowed))
        .await
        .unwrap_or(Err(Error("timeout")))
        .and_then(|body| {
            if search {
                results(&body)
            } else {
                excerpt(&domain, &body)
            }
        });
    match result {
        Err(Error("revoked")) => Err(Error("revoked")),
        Err(_) => Ok(if search {
            "暂时没有可用的搜索结果，请稍后再试。"
        } else {
            "暂时无法读取这个网页，请检查链接或直接发正文。"
        }
        .to_owned()),
        Ok(text) => Ok(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restricted_targets_and_explicit_queries() {
        for url in [
            "file:///tmp/a",
            "https://127.0.0.1",
            "https://2130706433",
            "https://[::1]/",
            "https://service.local",
            "https://admin@example.com",
            "https://example.com:8888",
            "https://example.com/?token=x",
            "https://example.com/#secret",
            "http://example.com",
        ] {
            assert!(page_url(url).is_err(), "{url}");
        }
        for ip in [
            "127.0.0.1",
            "0.0.0.0",
            "10.2.1.1",
            "169.254.169.254",
            "168.63.129.16",
            "100.65.2.3",
            "172.20.0.1",
            "192.168.1.1",
            "224.0.0.1",
            "198.18.0.1",
        ] {
            assert!(!public(ip.parse().unwrap()));
        }
        assert!(public("93.184.216.34".parse().unwrap()));
        let synthetic_phone = format!("18{:09}", 0);
        for query in [
            "短信验证码",
            "one\nsecond",
            synthetic_phone.as_str(),
            "a@example.com",
            "sk-xxxx",
            "",
        ] {
            assert!(search_url(query).is_err());
        }
        assert!(search_url("红茶 冲泡").is_ok());
        let [page, search] = skills();
        assert_eq!(
            argument(&page, "读取网页 https://example.org/AbC"),
            Some("https://example.org/AbC")
        );
        assert_eq!(argument(&search, "请帮我搜索 天气"), None);
    }

    #[test]
    fn bounded_source_labeled_text() {
        let html = r#"<title>茶</title><article><p>春茶<script>bad()</script><span hidden>bad</span>上市</p></article>"#;
        assert_eq!(
            excerpt("example.org", html).unwrap(),
            "网页摘录 · example.org\n茶\n春茶上市"
        );
        let rss = "<rss><channel><item><title>A &amp; B</title><link>https://example.org/</link></item><item><title>bad</title><link>file:///oops</link></item></channel></rss>";
        assert_eq!(
            results(rss).unwrap(),
            "搜索结果 · Bing\nA & B\nhttps://example.org/"
        );
        assert!(results("<html>interstitial</html>").is_err());
        assert!(excerpt("example.org", "<script>do()</script>").is_err());
    }

    #[tokio::test]
    #[ignore = "manual public HTTPS smoke test"]
    async fn live_public_pages() {
        let a = fetch(
            page_url("https://www.apple.com.cn/").unwrap(),
            false,
            || true,
        )
        .await;
        let b = fetch(
            search_url("Rust programming language").unwrap(),
            true,
            || true,
        )
        .await;
        let page = a.and_then(|body| excerpt("www.apple.com.cn", &body));
        let search = b.and_then(|body| results(&body));
        eprintln!(
            "page={:?}, search={:?}",
            page.as_ref().map(|x| x.len()),
            search.as_ref().map(|x| x.len())
        );
        assert!(page.unwrap().contains("Apple"));
        assert!(search.unwrap().contains("https://"));
    }
}
