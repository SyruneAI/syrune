//! Web tools: fetch a page, search for one.
//!
//! Fetch is deliberately not a general HTTP client. It follows redirects
//! manually so every hop can be checked, refuses loopback, private, link-local
//! and cloud-metadata addresses, caps the body, and returns text rather than
//! raw bytes. A page is untrusted input that the model will read and may act
//! on, so the tool must not become a way to reach the machine's own services.
//!
//! Search is best-effort and honest about it. Bing's HTML result page is the
//! primary source because DuckDuckGo now answers automated HTML requests with
//! a 202 challenge page; DuckDuckGo is kept as a fallback. If both parse no
//! results the tool says so instead of returning an empty list that looks like
//! "the web has nothing on this".

use futures_util::StreamExt;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;
use url::Url;

const MAX_BODY: usize = 512 * 1024;
const MAX_SEARCH_BODY: usize = 2 * 1024 * 1024;
const MAX_TEXT: usize = 24 * 1024;
const MAX_REDIRECTS: usize = 5;
const MAX_QUERY: usize = 400;
const MAX_RESULTS: usize = 8;
const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 \
     (KHTML, like Gecko) Chrome/122.0 Safari/537.36 Syrune/0.1";

#[derive(Debug, Clone, PartialEq)]
struct SearchHit {
    title: String,
    url: String,
    snippet: String,
}

fn builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(25))
        // Redirects are followed by `get` so each target can be validated.
        .redirect(reqwest::redirect::Policy::none())
}

/// A client whose DNS answer has already been checked and pinned.
///
/// Pinning matters because the check and the request are two separate steps:
/// without it a host that resolves to a public address for the check and a
/// private one for the request (DNS rebinding) would slip through.
async fn client_for(url: &Url) -> Result<reqwest::Client, String> {
    let host = url
        .host_str()
        .ok_or_else(|| "URL has no host".to_string())?;
    let port = url.port_or_known_default().unwrap_or(443);

    let mut builder = builder();

    if let Ok(ip) = host.parse::<IpAddr>() {
        if is_blocked_ip(ip) {
            return Err(format!(
                "{host} is a local or private address; refusing to fetch it"
            ));
        }
        return builder
            .build()
            .map_err(|e| format!("could not build HTTP client: {e}"));
    }

    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| format!("could not resolve {host}: {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("{host} did not resolve to any address"));
    }
    for addr in &addrs {
        if is_blocked_ip(addr.ip()) {
            return Err(format!(
                "{host} resolves to {} — a local or private address. Refusing to fetch it.",
                addr.ip()
            ));
        }
    }

    // Prefer IPv4: a machine with a broken IPv6 route should still reach the
    // page rather than failing after the check passed.
    let chosen = addrs.iter().find(|a| a.is_ipv4()).unwrap_or(&addrs[0]);
    builder = builder.resolve(host, *chosen);
    builder
        .build()
        .map_err(|e| format!("could not build HTTP client: {e}"))
}

/// True for addresses a web tool should never be able to reach.
///
/// The list is the union of ranges that mean "this machine or its local
/// network": loopback, RFC1918, carrier-grade NAT, link-local (including the
/// 169.254.169.254 metadata endpoint), unique-local IPv6, multicast and the
/// unspecified address. Public internet addresses are the only ones allowed.
fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_unspecified()
                || v4.is_multicast()
                || v4.is_documentation()
                || o[0] == 0
                // 100.64.0.0/10, carrier-grade NAT.
                || (o[0] == 100 && (o[1] & 0b1100_0000) == 64)
                // 192.0.0.0/24, IETF protocol assignments.
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_blocked_ip(IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                // fc00::/7 unique local
                || (first & 0xfe00) == 0xfc00
                // fe80::/10 link local
                || (first & 0xffc0) == 0xfe80
        }
    }
}

fn validate_url(url: &Url) -> Result<(), String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!(
            "only http and https are allowed, got {}",
            url.scheme()
        ));
    }
    if url.host_str().is_none() {
        return Err("URL has no host".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("URLs with embedded credentials are refused".into());
    }
    if url.as_str().len() > 2048 {
        return Err("URL is longer than 2048 characters".into());
    }
    Ok(())
}

/// GET a URL, following redirects one checked hop at a time.
async fn get(mut url: Url) -> Result<(reqwest::Response, Url), String> {
    for _ in 0..=MAX_REDIRECTS {
        validate_url(&url)?;
        let client = client_for(&url).await?;
        let response = client
            .get(url.clone())
            .header(
                reqwest::header::ACCEPT,
                "text/html,application/xhtml+xml,text/plain;q=0.9,application/json;q=0.8,*/*;q=0.5",
            )
            .header(reqwest::header::ACCEPT_LANGUAGE, "en-US,en;q=0.9")
            .send()
            .await
            .map_err(|e| format!("could not reach {url}: {e}"))?;

        if response.status().is_redirection() {
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| format!("{url} redirected without a Location header"))?;
            let next = url
                .join(location)
                .map_err(|e| format!("{url} redirected to an invalid URL: {e}"))?;
            // The next loop iteration validates it again, including the DNS
            // lookup. A redirect to localhost is the obvious attack.
            url = next;
            continue;
        }
        return Ok((response, url));
    }
    Err(format!("too many redirects (more than {MAX_REDIRECTS})"))
}

/// Read a response body up to `limit` bytes, streaming so an unbounded or
/// lying Content-Length cannot allocate the machine out of memory.
async fn read_limited(
    response: reqwest::Response,
    limit: usize,
    url: &Url,
) -> Result<Vec<u8>, String> {
    if let Some(len) = response.content_length() {
        if len as usize > limit {
            return Err(format!(
                "{url} is {len} bytes — too large to read (limit {limit})"
            ));
        }
    }
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("could not read {url}: {e}"))?;
        if body.len() + chunk.len() > limit {
            return Err(format!(
                "{url} is larger than the {limit} byte limit. Fetch a more specific page."
            ));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

pub async fn fetch(raw_url: &str) -> Result<String, String> {
    let url = Url::parse(raw_url.trim()).map_err(|e| format!("not a valid URL: {e}"))?;
    validate_url(&url)?;

    let (response, final_url) = get(url).await?;
    let status = response.status();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    if !content_type.is_empty() && !is_textual(&content_type) {
        return Err(format!(
            "{final_url} returned {content_type}, which is not text. This tool reads pages, not binaries."
        ));
    }

    let body = read_limited(response, MAX_BODY, &final_url).await?;
    let raw = String::from_utf8_lossy(&body).to_string();

    let is_html = content_type.contains("html")
        || content_type.contains("xml")
        || raw.trim_start().starts_with('<');
    let title = if is_html { document_title(&raw) } else { None };
    let text = if is_html { html_to_text(&raw) } else { raw };

    let mut out = text.trim().to_string();
    if out.len() > MAX_TEXT {
        let mut cut = MAX_TEXT;
        while cut > 0 && !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
        out.push_str("\n\n[truncated]");
    }

    let mut header = format!("[{status}] {final_url}");
    if final_url.as_str() != raw_url.trim() {
        header.push_str(&format!("\n[redirected from {raw_url}]"));
    }
    if let Some(title) = title {
        header.push_str(&format!("\n\n{title}"));
    }
    Ok(format!("{header}\n\n{out}"))
}

fn is_textual(content_type: &str) -> bool {
    content_type.starts_with("text/")
        || content_type.contains("json")
        || content_type.contains("xml")
        || content_type.contains("javascript")
        || content_type.contains("x-yaml")
        || content_type.contains("yaml")
}

pub async fn search(query: &str) -> Result<String, String> {
    let query = query.trim();
    if query.is_empty() {
        return Err("query is empty".into());
    }
    if query.chars().count() > MAX_QUERY {
        return Err(format!(
            "query is longer than {MAX_QUERY} characters; shorten it"
        ));
    }

    let mut failures = Vec::new();

    // Preference order: Tavily (when a key is present), then our own scraped
    // fallbacks. A quota or key failure is never fatal; it just moves on.
    match search_tavily(query).await {
        Ok(hits) if !hits.is_empty() => return Ok(format_results(query, &hits, "Tavily")),
        Ok(_) => failures.push("Tavily returned no results".to_string()),
        Err(error) => failures.push(format!("Tavily: {error}")),
    }

    match search_bing(query).await {
        Ok(hits) if !hits.is_empty() => return Ok(format_results(query, &hits, "Bing")),
        Ok(_) => failures.push("Bing returned no parsable results".to_string()),
        Err(error) => failures.push(format!("Bing: {error}")),
    }

    match search_ddg(query).await {
        Ok(hits) if !hits.is_empty() => return Ok(format_results(query, &hits, "DuckDuckGo")),
        Ok(_) => failures.push("DuckDuckGo returned no parsable results".to_string()),
        Err(error) => failures.push(format!("DuckDuckGo: {error}")),
    }

    Err(format!(
        "no search backend returned results ({}). The endpoints may be rate-limiting this machine; try again, or fetch a known URL directly.",
        failures.join("; ")
    ))
}

/// Tavily's hosted search. Used when a key is available, because its results
/// are cleaner than scraping a search page and the snippets are already text.
///
/// The key is never sent in a URL: Tavily takes it in the JSON body, so it
/// cannot end up in a proxy log or an error message the way a query parameter
/// can. If the key is missing, invalid, rate-limited, or the account is out of
/// credits, the caller falls back to the local Bing/DuckDuckGo path.
async fn search_tavily(query: &str) -> Result<Vec<SearchHit>, String> {
    let key = std::env::var("TAVILY_API_KEY")
        .ok()
        .or_else(|| crate::secrets::get("tavily").ok().flatten())
        .filter(|key| !key.trim().is_empty())
        .ok_or_else(|| "no Tavily key configured".to_string())?;

    let url = Url::parse("https://api.tavily.com/search").map_err(|e| e.to_string())?;
    let client = client_for(&url).await?;
    let response = client
        .post(url.clone())
        .json(&serde_json::json!({
            "api_key": key.trim(),
            "query": query,
            "search_depth": "basic",
            "max_results": MAX_RESULTS,
            "include_answer": false,
            "include_raw_content": false,
        }))
        .send()
        .await
        .map_err(|e| format!("could not reach Tavily: {e}"))?;

    let status = response.status();
    if !status.is_success() {
        let body = read_limited(response, 16 * 1024, &url)
            .await
            .unwrap_or_default();
        let detail = String::from_utf8_lossy(&body);
        return Err(format!(
            "Tavily returned {status}: {}",
            detail.chars().take(200).collect::<String>()
        ));
    }

    let body = read_limited(response, MAX_SEARCH_BODY, &url).await?;
    let value: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| format!("Tavily returned invalid JSON: {e}"))?;
    let hits = parse_tavily(&value);
    if hits.is_empty() {
        return Err("Tavily returned no results".into());
    }
    Ok(hits)
}

/// Turn Tavily's JSON into the same `SearchHit` shape as the scraped paths.
fn parse_tavily(value: &serde_json::Value) -> Vec<SearchHit> {
    let mut hits = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in value
        .get("results")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
    {
        let title = item
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let link = item
            .get("url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let snippet = item
            .get("content")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if title.is_empty() || !link.starts_with("http") || !seen.insert(link.to_string()) {
            continue;
        }
        let snippet = snippet.chars().take(400).collect::<String>();
        hits.push(SearchHit {
            title: title.to_string(),
            url: link.to_string(),
            snippet,
        });
        if hits.len() >= MAX_RESULTS {
            break;
        }
    }
    hits
}

async fn search_bing(query: &str) -> Result<Vec<SearchHit>, String> {
    let url = Url::parse_with_params(
        "https://www.bing.com/search",
        &[
            ("q", query),
            ("setlang", "en"),
            ("cc", "us"),
            ("count", "20"),
        ],
    )
    .map_err(|e| e.to_string())?;

    let (response, final_url) = get(url).await?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("{final_url} returned {status}"));
    }
    let body = read_limited(response, MAX_SEARCH_BODY, &final_url).await?;
    Ok(parse_bing(&String::from_utf8_lossy(&body)))
}

async fn search_ddg(query: &str) -> Result<Vec<SearchHit>, String> {
    let url = Url::parse_with_params("https://html.duckduckgo.com/html/", &[("q", query)])
        .map_err(|e| e.to_string())?;

    let (response, final_url) = get(url).await?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("{final_url} returned {status}"));
    }
    let body = read_limited(response, MAX_SEARCH_BODY, &final_url).await?;
    Ok(parse_ddg(&String::from_utf8_lossy(&body)))
}

fn format_results(query: &str, hits: &[SearchHit], source: &str) -> String {
    let mut out = format!("Results for \"{query}\" ({source}):\n\n");
    for (i, hit) in hits.iter().take(MAX_RESULTS).enumerate() {
        out.push_str(&format!("{}. {}\n   {}\n", i + 1, hit.title, hit.url));
        if !hit.snippet.is_empty() {
            out.push_str(&format!("   {}\n", hit.snippet));
        }
        out.push('\n');
    }
    out.push_str("Fetch a result with web_fetch to read it in full. Prefer primary sources over aggregators.");
    out
}

/// Parse Bing's HTML results.
///
/// Bing wraps outbound links in `bing.com/ck/a?...&u=a1<base64url>`. The `u`
/// parameter is the only reliable way back to the real URL; following the
/// wrapper would work but doubles every search's network cost and teaches the
/// model to fetch redirectors.
fn parse_bing(html: &str) -> Vec<SearchHit> {
    let mut hits = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut rest = html;

    while let Some(start) = rest.find("<li class=\"b_algo") {
        let block_start = start;
        let after = &rest[block_start..];
        let end = after[10..]
            .find("<li class=\"b_algo")
            .map(|i| i + 10)
            .unwrap_or(after.len());
        let block = &after[..end];

        let Some(title_html) = between(block, "<h2", "</h2>") else {
            rest = &after[end..];
            continue;
        };
        let Some(href) = attribute(title_html, "<a", "href") else {
            rest = &after[end..];
            continue;
        };
        let title = clean_text(title_html);
        let link = decode_bing_link(&href);
        let snippet = between(block, "<p", "</p>")
            .map(clean_text)
            .unwrap_or_default();

        if !title.is_empty() && link.starts_with("http") && seen.insert(link.clone()) {
            hits.push(SearchHit {
                title,
                url: link,
                snippet,
            });
        }
        rest = &after[end..];
    }
    hits
}

/// Extract the text between an opening marker and a closing marker, starting
/// after the opening marker's first tag end if it is a tag.
fn between<'a>(input: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = input.find(open)?;
    let after_open = &input[start..];
    // For a tag opener like `<h2 class="...">`, skip to the end of the tag.
    let content_start = after_open.find('>').map(|i| i + 1).unwrap_or(0);
    let content = &after_open[content_start..];
    let end = content.find(close)?;
    Some(&content[..end])
}

/// Read an attribute value from the first matching tag.
fn attribute(input: &str, tag: &str, name: &str) -> Option<String> {
    let start = input.find(tag)?;
    let tag_text = &input[start..];
    let end = tag_text.find('>')?;
    let tag_text = &tag_text[..end];
    let needle = format!("{name}=\"");
    let value_start = tag_text.find(&needle)? + needle.len();
    let value = &tag_text[value_start..];
    let value_end = value.find('"')?;
    Some(decode_entities(&value[..value_end]))
}

fn decode_bing_link(raw: &str) -> String {
    let decoded = decode_entities(raw);
    if let Ok(url) = Url::parse(&decoded) {
        for (key, value) in url.query_pairs() {
            if key == "u" {
                if let Some(encoded) = value.strip_prefix("a1") {
                    if let Some(real) = base64url_decode(encoded) {
                        if real.starts_with("http") {
                            return real;
                        }
                    }
                }
                if value.starts_with("http") {
                    return value.to_string();
                }
            }
        }
    }
    if decoded.starts_with("//") {
        format!("https:{decoded}")
    } else {
        decoded
    }
}

fn base64url_decode(input: &str) -> Option<String> {
    fn value(byte: u8) -> Option<u8> {
        match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'-' | b'+' => Some(62),
            b'_' | b'/' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::new();
    let mut buffer: u32 = 0;
    let mut bits = 0;
    for byte in input.bytes() {
        if byte == b'=' {
            break;
        }
        let v = value(byte)?;
        buffer = (buffer << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    String::from_utf8(out).ok()
}

/// Pull results out of DuckDuckGo's HTML without a DOM parser.
///
/// Deliberately tolerant: it scans for the result anchors and reads the nearest
/// following snippet. If the markup changes, this returns fewer results or none,
/// and the caller reports that instead of pretending the web is empty.
fn parse_ddg(html: &str) -> Vec<SearchHit> {
    let mut results = Vec::new();
    let mut seen = std::collections::HashSet::new();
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
        let title = clean_text(&title_rest[..title_end]);

        let snippet = title_rest
            .find("result__snippet")
            .and_then(|s| {
                let seg = &title_rest[s..];
                let open = seg.find('>')?;
                let close = seg[open..].find("</a>")?;
                Some(clean_text(&seg[open + 1..open + close]))
            })
            .unwrap_or_default();

        let link = normalise_ddg_link(raw_link);
        if !title.is_empty() && !link.is_empty() && seen.insert(link.clone()) {
            results.push(SearchHit {
                title,
                url: link,
                snippet,
            });
        }
        rest = &title_rest[title_end..];
    }
    results
}

/// DuckDuckGo wraps outbound links in a redirect. Pull the real target out.
fn normalise_ddg_link(raw: &str) -> String {
    let decoded = decode_entities(raw);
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

fn document_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let after = &html[start..];
    let open = after.find('>')? + 1;
    let close = after[open..].find("</title")?;
    let title = clean_text(&after[open..open + close]);
    if title.is_empty() {
        None
    } else {
        Some(title)
    }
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
        for tag in [
            "script", "style", "noscript", "svg", "head", "nav", "footer",
        ] {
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
            || tag.starts_with("<hr")
        {
            out.push('\n');
        }
        rest = &tail[gt + 1..];
    }
    out.push_str(rest);

    let text = decode_entities(&out);

    text.lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Strip tags and decode entities. Used for result titles and snippets.
fn clean_text(input: &str) -> String {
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
    decode_entities(&out)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn decode_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;

    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        let after = &rest[index..];
        let Some(end) = after.find(';') else {
            out.push('&');
            rest = &after[1..];
            continue;
        };
        if end > 12 {
            out.push('&');
            rest = &after[1..];
            continue;
        }
        let entity = &after[1..end];
        let decoded = match entity {
            "amp" => Some("&".to_string()),
            "lt" => Some("<".to_string()),
            "gt" => Some(">".to_string()),
            "quot" => Some("\"".to_string()),
            "apos" => Some("'".to_string()),
            "nbsp" => Some(" ".to_string()),
            "mdash" => Some("—".to_string()),
            "ndash" => Some("–".to_string()),
            "hellip" => Some("…".to_string()),
            "rsquo" => Some("’".to_string()),
            "lsquo" => Some("‘".to_string()),
            "ldquo" => Some("“".to_string()),
            "rdquo" => Some("”".to_string()),
            "middot" => Some("·".to_string()),
            _ => {
                let codepoint = entity
                    .strip_prefix("#x")
                    .or_else(|| entity.strip_prefix("#X"))
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .or_else(|| {
                        entity
                            .strip_prefix('#')
                            .and_then(|dec| dec.parse::<u32>().ok())
                    });
                codepoint.and_then(char::from_u32).map(|c| c.to_string())
            }
        };
        match decoded {
            Some(text) => {
                out.push_str(&text);
                rest = &after[end + 1..];
            }
            None => {
                out.push('&');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    out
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
    fn decodes_numeric_and_named_entities() {
        assert_eq!(
            decode_entities("a &amp; b &#39;c&#39; &quot;d&quot;"),
            "a & b 'c' \"d\""
        );
        assert_eq!(decode_entities("&#x27;x&#x27;"), "'x'");
        assert_eq!(decode_entities("A&nbsp;B&hellip;"), "A B…");
    }

    #[test]
    fn extracts_document_title() {
        assert_eq!(
            document_title("<html><head><title>Rust &amp; reqwest</title></head></html>"),
            Some("Rust & reqwest".to_string())
        );
    }

    #[test]
    fn decodes_duckduckgo_redirect_links() {
        let raw = "//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fa%3Fb%3D1&amp;rut=xyz";
        assert_eq!(normalise_ddg_link(raw), "https://example.com/a?b=1");
    }

    #[test]
    fn decodes_bing_redirect_links() {
        // a1 + base64url("https://example.com/docs")
        let raw = "https://www.bing.com/ck/a?!&&p=abc&u=a1aHR0cHM6Ly9leGFtcGxlLmNvbS9kb2Nz&ntb=1";
        assert_eq!(decode_bing_link(raw), "https://example.com/docs");
    }

    #[test]
    fn parses_bing_results() {
        let html = r#"
          <ol id="b_results">
            <li class="b_algo" data-id="1">
              <h2><a href="https://www.bing.com/ck/a?u=a1aHR0cHM6Ly9leGFtcGxlLmNvbS9kb2Nz">Example <strong>docs</strong></a></h2>
              <p class="b_lineclamp">A short <em>snippet</em> &amp; more.</p>
            </li>
            <li class="b_algo" data-id="2">
              <h2><a href="https://other.example/page">Other page</a></h2>
              <p>Second result.</p>
            </li>
          </ol>
        "#;
        let hits = parse_bing(html);
        assert_eq!(hits.len(), 2, "{hits:?}");
        assert_eq!(hits[0].title, "Example docs");
        assert_eq!(hits[0].url, "https://example.com/docs");
        assert_eq!(hits[0].snippet, "A short snippet & more.");
        assert_eq!(hits[1].url, "https://other.example/page");
    }

    #[test]
    fn parses_tavily_json_and_dedupes() {
        let value = serde_json::json!({
            "results": [
                {"title": "Docs", "url": "https://example.com/docs", "content": "A short snippet."},
                {"title": "", "url": "https://ignored.example", "content": "no title"},
                {"title": "Docs duplicate", "url": "https://example.com/docs", "content": "dupe"}
            ]
        });
        let hits = parse_tavily(&value);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "Docs");
        assert_eq!(hits[0].url, "https://example.com/docs");
    }

    #[test]
    fn private_and_local_addresses_are_blocked() {
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fc00::1",
            "fe80::1",
        ] {
            let ip: IpAddr = ip.parse().unwrap();
            assert!(is_blocked_ip(ip), "{ip} should be blocked");
        }
    }

    #[test]
    fn public_addresses_are_allowed() {
        for ip in ["1.1.1.1", "8.8.8.8", "2606:4700:4700::1111"] {
            let ip: IpAddr = ip.parse().unwrap();
            assert!(!is_blocked_ip(ip), "{ip} should be allowed");
        }
    }

    /// Run with `cargo test --lib live_web -- --ignored` and a network.
    #[tokio::test]
    #[ignore = "requires network access"]
    async fn live_web_search_and_fetch() {
        let results = search("rust reqwest").await.expect("search failed");
        assert!(results.contains("http"), "{results}");
        let page = fetch("https://example.com").await.expect("fetch failed");
        assert!(page.contains("Example Domain"), "{page}");
    }

    #[test]
    fn rejects_file_urls_and_credentials() {
        let file = Url::parse("file:///etc/passwd").unwrap();
        assert!(validate_url(&file).is_err());
        let creds = Url::parse("https://user:pass@example.com/").unwrap();
        assert!(validate_url(&creds).is_err());
    }
}
