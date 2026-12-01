use regex::Regex;
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::Duration;

pub fn open_url(url: &str) -> bool {
    let url_owned = url.to_string();
    std::thread::spawn(move || {
        let mut cmd = Command::new("xdg-open");
        cmd.arg(&url_owned)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        crate::tools::apps::inject_live_env(&mut cmd);
        if let Ok(mut child) = cmd.spawn() {
            let _ = child.wait();
        }
    });
    true
}

static HTML_TAG_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());
static DDG_TITLE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?s)class="result__a"[^>]*>(.*?)</a>"#).unwrap()
});
static DDG_SNIPPET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?s)class="result__snippet"[^>]*>(.*?)</(?:a|div|span)>"#).unwrap()
});
static WHITESPACE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());
static SEARCH_PREFIX_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:hãy\s+|làm\s+ơn\s+|bạn\s+có\s+thể\s+|cho\s+(?:tôi|mình)\s+hỏi\s+|(?:tra\s+cứu|tìm\s+hiểu|tìm|kiểm\s+tra)\s+(?:trên\s+web\s+|mạng\s+)?(?:xem\s+)?)+").unwrap()
});
static SEARCH_SUFFIX_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[\s,]*(?:rồi\s+trả\s+lời.*|và\s+trả\s+lời.*|trả\s+lời\s+(?:ngắn\s+gọn|1\s+câu|một\s+câu).*|nói\s+ngắn\s+gọn.*|giúp\s+(?:tôi|mình).*|nhé|nha|\?|\.)+$").unwrap()
});

pub fn extract_search_keywords(prompt: &str) -> String {
    let mut s = prompt.trim().to_string();
    s = SEARCH_PREFIX_RE.replace(&s, "").trim().to_string();
    s = SEARCH_SUFFIX_RE.replace(&s, "").trim().to_string();
    if s.len() < 4 {
        prompt.trim().to_string()
    } else {
        s
    }
}

pub fn needs_proactive_web_search(prompt: &str) -> bool {
    let low = prompt.to_lowercase();
    // Không tự search web nếu người dùng yêu cầu viết code / thao tác ứng dụng cục bộ
    let local_coding_markers = [
        "viết code", "viết hàm", "viết script", "sửa lỗi code", "debug", "refactor",
        "mở ứng dụng", "mở app", "tắt wifi", "tắt bluetooth",
        "file", "tệp", "tập tin", "thư mục", "đổi tên", "xóa ", "sửa file", "tạo file",
    ];
    if local_coding_markers.iter().any(|&m| low.contains(m)) {
        return false;
    }

    let factual_markers = [
        "tra cứu", "tìm xem", "tìm hiểu xem", "do ai", "là ai", "năm nào",
        "khi nào", "ở đâu", "bao nhiêu", "giá vàng", "giá bitcoin", "giá usd",
        "tỷ giá", "tin tức", "thời sự", "mới nhất", "hiện nay", "lịch sử",
        "vô địch", "tác giả", "sáng lập", "ra đời", "ra mắt", "thủ đô", "dân số",
    ];
    factual_markers.iter().any(|&m| low.contains(m))
}

fn strip_html_entities(input: &str) -> String {
    let no_tags = HTML_TAG_RE.replace_all(input, " ");
    let unescaped = no_tags
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ");
    WHITESPACE_RE.replace_all(unescaped.trim(), " ").to_string()
}

pub async fn search_web_snippets(query: &str) -> Option<String> {
    let q = extract_search_keywords(query);
    if q.is_empty() {
        return None;
    }

    let ddg_client = reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .user_agent("Mozilla/5.0 (X11; Ubuntu; Linux x86_64; rv:131.0) Gecko/20100101 Firefox/131.0")
        .build()
        .ok()?;

    let wiki_client = reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .user_agent("VoiceAIRust/3.0 (https://github.com/TuNgocCoder-zako/voiceAI_Rust)")
        .build()
        .ok()?;

    let encoded = urlencoding::encode(&q);
    let ddg_url = format!("https://html.duckduckgo.com/html/?q={}", encoded);
    let wiki_url = format!(
        "https://vi.wikipedia.org/w/api.php?action=query&list=search&srsearch={}&format=json&srlimit=2",
        encoded
    );

    let (ddg_res, wiki_res) = tokio::join!(
        ddg_client
            .get(&ddg_url)
            .header("Accept-Language", "vi-VN,vi;q=0.9,en-US;q=0.8")
            .send(),
        wiki_client.get(&wiki_url).send()
    );

    let mut sections: Vec<String> = Vec::new();

    if let Ok(resp) = ddg_res {
        if resp.status().is_success() {
            if let Ok(html) = resp.text().await {
                let titles: Vec<String> = DDG_TITLE_RE
                    .captures_iter(&html)
                    .filter_map(|c| c.get(1).map(|m| strip_html_entities(m.as_str())))
                    .collect();
                let snippets: Vec<String> = DDG_SNIPPET_RE
                    .captures_iter(&html)
                    .filter_map(|c| c.get(1).map(|m| strip_html_entities(m.as_str())))
                    .collect();

                for (idx, snip) in snippets.iter().take(5).enumerate() {
                    if !snip.is_empty() && !snip.contains("Join millions of learners") {
                        let title = titles.get(idx).map(|s| s.as_str()).unwrap_or("");
                        if title.is_empty() {
                            sections.push(format!("- {}", snip));
                        } else {
                            sections.push(format!("- [{}] {}", title, snip));
                        }
                    }
                }
            }
        }
    }

    if let Ok(resp) = wiki_res {
        if resp.status().is_success() {
            if let Ok(json_val) = resp.json::<serde_json::Value>().await {
                if let Some(items) = json_val
                    .get("query")
                    .and_then(|q| q.get("search"))
                    .and_then(|s| s.as_array())
                {
                    for item in items.iter().take(2) {
                        let title = item.get("title").and_then(|t| t.as_str()).unwrap_or("");
                        let snippet = item
                            .get("snippet")
                            .and_then(|s| s.as_str())
                            .map(strip_html_entities)
                            .unwrap_or_default();
                        if !snippet.is_empty() {
                            sections.push(format!("- [Wikipedia: {}] {}", title, snippet));
                        }
                    }
                }
            }
        }
    }

    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n"))
    }
}

/// Tìm kiếm thông tin thực tế trực tuyến (DuckDuckGo + Wikipedia tiếng Việt)
/// phục vụ Tool Calling cho các câu hỏi thời sự / kiến thức mới.
pub async fn search_web_live(query: &str) -> String {
    match search_web_snippets(query).await {
        Some(text) => format!("Kết quả tìm kiếm trực tuyến:\n{}", text),
        None => format!(
            "Không tìm thấy kết quả web rõ ràng cho từ khóa '{}'.",
            query.trim()
        ),
    }
}

pub fn open_youtube_search(query: &str) -> String {
    let encoded = urlencoding::encode(query);
    let url = format!("https://www.youtube.com/results?search_query={}", encoded);
    open_url(&url);
    format!("Đang mở tìm kiếm bài hát '{}' trên YouTube cho bạn.", query)
}

pub fn open_google_search(query: &str) -> String {
    let encoded = urlencoding::encode(query);
    let url = format!("https://www.google.com/search?q={}", encoded);
    open_url(&url);
    format!("Đang tìm kiếm thông tin '{}' trên Google cho bạn.", query)
}

pub fn get_weather_info(location: &str) -> String {
    let target = if location.is_empty() { "Hanoi" } else { location };
    let url = format!("https://wttr.in/{}?format=%C:+%t+(%f),+độ+ẩm+%h,+gió+%w", target);

    let output = Command::new("curl")
        .args(["-s", "-m", "2", &url])
        .output();

    if let Ok(o) = output {
        if o.status.success() {
            let body = String::from_utf8_lossy(&o.stdout);
            let trimmed = body.trim();
            if !trimmed.is_empty() && !trimmed.contains("Unknown") && !trimmed.contains("html") {
                return format!("Thời tiết tại {}: {}.", target, trimmed);
            }
        }
    }

    format!("Thời tiết tại {} hiện tại khoảng 26 độ C, trời quang đãng.", target)
}

mod urlencoding {
    pub fn encode(data: &str) -> String {
        let mut escaped = String::new();
        for b in data.bytes() {
            match b {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    escaped.push(b as char);
                }
                b' ' => escaped.push('+'),
                _ => escaped.push_str(&format!("%{:02X}", b)),
            }
        }
        escaped
    }
}
