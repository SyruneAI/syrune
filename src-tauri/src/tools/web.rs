//! Web tools: fetch a page, search for one.
//!
//! Both are best-effort and both are honest about it. Search uses DuckDuckGo's
//! HTML endpoint, which needs no key and can change shape without notice; if the
//! parse fails, the tool says so rather than returning an empty list that looks
//! like "no results".

use anyhow::Context;
use std::time::Duration;

const MAX_BODY: usize = 512 * 1024;
const MAX_TEXT: usize = 24 * 1024;
const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 \
     (KHTML, like Gecko) Chrome/122.0 Safari/537.36 Syrune/0.1";

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(25))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .expect("client config is static and valid")
}

pub async fn fetch(url: &str) -> Result<String, String> {
    // Only http(s). `file://` here would read the disk from a tool that is
    // supposed to reach the network, which is the wrong boundary.
    let parsed = url::Url::parse(url).map_err(|e| format!("not a valid URL: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!(
            "only http and https are allowed, got {}",
            parsed.scheme()
        ));
    }

    let response = client()
        .get(parsed)
        .send()
        .await
        .map_err(|e| format!("could not reach {url}: {e}"))?;

    let status = response.status();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let body = response
        .bytes()
        .await
        .map_err(|e| format!("could not read {url}: {e}"))?;

    if body.len() > MAX_BODY {
        return Err(format!(
            "{url} is {} bytes — too large to read. Fetch a more specific page.",
            body.len()
        ));
    }
    let raw = String::from_utf8_lossy(&body).to_string();

    let text = if content_type.contains("html") || raw.trim_start().starts_with('<') {
        html_to_text(&raw)
    } else {
        raw
    };

    let mut out = text.trim().to_string();
    if out.len() > MAX_TEXT {
        let mut cut = MAX_TEXT;
        while cut > 0 && !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
        out.push_str("\n\n[truncated]");
    }
    Ok(format!("[{status}] {url}\n\n{out}"))
}

pub async fn search(query: &str) -> Result<String, String> {
    if query.trim().is_empty() {
        return Err("query is empty".into());
    }
    let url = format!(
        "https://html.duckduckgo.com/html/?q={}",
        percent_encoding::utf8_percent_encode(query, percent_encoding::NON_ALPHANUMERIC)
    );

    let response = client()
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("search request failed: {e}"))?;
    let body = response
        .text()
        .await
        .context("reading search results failed")
        .map_err(|e: anyhow::Error| e.to_string())?;

    let results = parse_ddg(&body);
    if results.is_empty() {
        return Err(
            "the search returned no parsable results — the endpoint's markup may have changed"
                .to_string(),
        );
    }

    let mut out = String::new();
    for (i, (title, link, snippet)) in results.iter().take(10).enumerate() {
        out.push_str(&format!("{}. {title}\n   {link}\n", i + 1));
        if !snippet.is_empty() {
            out.push_str(&format!("   {snippet}\n"));
        }
        out.push('\n');
    }
    Ok(out)
}

/// Pull results out of DuckDuckGo's HTML without a DOM parser.
///
/// Deliberately tolerant: it scans for the result anchors and reads the nearest
/// following snippet. If the markup changes, this returns fewer results or none,
/// and the caller reports that instead of pretending the web is empty.
fn parse_ddg(html: &str) -> Vec<(String, String, String)> {
    let mut results = Vec::new();
    let mut rest = html;

    while let Some(start) = rest.find("result__a") {
        let after = &rest[start..];
        let Some(href_start) = after.find("href=\"") else {
            break;
        };
        let href_rest = &after[href_start + 6..];
        let Some(href_end) = href_rest.find('"') else {
            break;
        };
        let raw_link = &href_rest[..href_end];

        let Some(close) = href_rest.find('>') else {
            break;
        };
        let title_rest = &href_rest[close + 1..];
        let Some(title_end) = title_rest.find("</a>") else {
            break;
        };
        let title = strip_tags(&title_rest[..title_end]);

        // The snippet lives in the next `result__snippet` block after this anchor.
        let snippet = title_rest
            .find("result__snippet")
            .and_then(|s| {
                let seg = &title_rest[s..];
                let open = seg.find('>')?;
                let close = seg[open..].find("</a>")?;
                Some(strip_tags(&seg[open + 1..open + close]))
            })
            .unwrap_or_default();

        let link = normalise_ddg_link(raw_link);
        if !title.is_empty() && !link.is_empty() {
            results.push((title, link, snippet));
        }
        rest = &title_rest[title_end..];
    }
    results
}

/// DuckDuckGo wraps outbound links in a redirect. Pull the real target out.
fn normalise_ddg_link(raw: &str) -> String {
    let decoded = raw.replace("&amp;", "&");
    if let Some(pos) = decoded.find("uddg=") {
        let tail = &decoded[pos + 5..];
        let end = tail.find('&').unwrap_or(tail.len());
        let encoded = &tail[..end];
        return percent_decode(encoded);
    }
    if decoded.starts_with("//") {
        return format!("https:{decoded}");
    }
    decoded
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(value) = u8::from_str_radix(hex, 16) {
                out.push(value);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Strip tags, scripts and styles and collapse whitespace.
fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let mut rest = html;

    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        let tail = &rest[lt..];

        // Drop the contents of script/style/noscript entirely — otherwise every
        // page returns a wall of JavaScript before any prose.
        let mut skipped = false;
        for tag in ["script", "style", "noscript", "svg", "head"] {
            let open = format!("<{tag}");
            if tail.to_ascii_lowercase().starts_with(&open) {
                let close = format!("</{tag}>");
                if let Some(end) = tail.to_ascii_lowercase().find(&close) {
                    rest = &tail[end + close.len()..];
                } else {
                    rest = "";
                }
                skipped = true;
                break;
            }
        }
        if skipped {
            continue;
        }

        let Some(gt) = tail.find('>') else { break };
        let tag = &tail[..=gt];
        // Block-level tags become newlines so paragraphs do not run together.
        if tag.starts_with("</p")
            || tag.starts_with("<br")
            || tag.starts_with("</div")
            || tag.starts_with("</li")
            || tag.starts_with("</h")
            || tag.starts_with("</tr")
        {
            out.push('\n');
        }
        rest = &tail[gt + 1..];
    }
    out.push_str(rest);

    let text = out
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");

    text.lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn strip_tags(input: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in input.chars() {
        match c {
            '<' => depth += 1,
            '>' => depth = (depth - 1).max(0),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&#x27;", "'")
        .replace("&quot;", "\"")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_scripts_and_collapses_space() {
        let html = "<html><head><style>b{}</style></head><body><p>Hello   world</p>\
                    <script>var x = 1;</script><div>Second</div></body></html>";
        let text = html_to_text(html);
        assert!(text.contains("Hello world"), "{text}");
        assert!(text.contains("Second"), "{text}");
        assert!(!text.contains("var x"), "{text}");
    }

    #[test]
    fn decodes_duckduckgo_redirect_links() {
        let raw = "//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fa%3Fb%3D1&amp;rut=xyz";
        assert_eq!(normalise_ddg_link(raw), "https://example.com/a?b=1");
    }
}
