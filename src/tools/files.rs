use crate::core::nlu::normalize::strip_vietnamese_accents;
use crate::tools::apps::inject_live_env;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, UNIX_EPOCH};
use walkdir::WalkDir;

const MAX_WALK_DEPTH: usize = 8;
const MAX_WALK_ENTRIES: usize = 30_000;
const MAX_READ_BYTES: u64 = 512 * 1024;
const MAX_READ_CHARS: usize = 4000;
const PENDING_DELETE_TTL_SECS: u64 = 180;
const MAX_DELETE_BATCH: usize = 15;

static TURN_COUNTER: AtomicU64 = AtomicU64::new(1);
static HAS_PENDING_DELETE: AtomicBool = AtomicBool::new(false);
static PENDING_DELETE: Mutex<Option<PendingDeleteBatch>> = Mutex::new(None);

#[derive(Debug, Clone)]
pub struct FoundFile {
    pub path: PathBuf,
    pub size_bytes: u64,
    pub modified_secs: u64,
    pub score: i32,
    pub is_dir: bool,
}

#[derive(Debug, Clone)]
struct PendingDeleteBatch {
    entries: Vec<FoundFile>,
    created_turn: u64,
    created_at: Instant,
}

/// Tăng bộ đếm lượt người dùng để khóa an toàn không cho AI tự request + confirm xóa trong cùng 1 lượt.
pub fn advance_user_turn() -> u64 {
    TURN_COUNTER.fetch_add(1, Ordering::SeqCst) + 1
}

pub fn current_user_turn() -> u64 {
    TURN_COUNTER.load(Ordering::SeqCst)
}

fn protected_top_level_dirs() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let home_canon = fs::canonicalize(&home).unwrap_or_else(|_| home.clone());
    let mut list = vec![home_canon.clone()];

    let known: Vec<Option<PathBuf>> = vec![
        dirs::document_dir(),
        dirs::download_dir(),
        dirs::desktop_dir(),
        dirs::picture_dir(),
        dirs::audio_dir(),
        dirs::video_dir(),
        Some(home.join("Documents")),
        Some(home.join("Downloads")),
        Some(home.join("Desktop")),
        Some(home.join("Pictures")),
        Some(home.join("Music")),
        Some(home.join("Videos")),
        Some(home.join("Projects")),
        Some(home.join("IdeaProjects")),
        Some(home.join("Mẫu")),
        Some(home.join("snap")),
        Some(home.join("Postman")),
        Some(home.join("Applications")),
        Some(home.join("docker")),
    ];
    for item in known.into_iter().flatten() {
        let canon = fs::canonicalize(&item).unwrap_or(item);
        if canon != home_canon {
            list.push(canon);
        }
    }
    list
}

fn is_protected_base_dir(canon_path: &Path) -> bool {
    protected_top_level_dirs().iter().any(|p| p == canon_path)
}

/// Danh sách các thư mục gốc an toàn trong $HOME (hỗ trợ XDG tiếng Việt, tiếng Anh và thư mục tùy chọn do người dùng tạo).
pub fn allowed_home_roots() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let home_canon = fs::canonicalize(&home).unwrap_or_else(|_| home.clone());

    let mut candidates: Vec<Option<PathBuf>> = vec![
        dirs::document_dir(),
        dirs::download_dir(),
        dirs::desktop_dir(),
        dirs::picture_dir(),
        dirs::audio_dir(),
        dirs::video_dir(),
        Some(home.join("Documents")),
        Some(home.join("Downloads")),
        Some(home.join("Desktop")),
        Some(home.join("Pictures")),
        Some(home.join("Projects")),
        Some(home.join("IdeaProjects")),
    ];

    if let Ok(read_dir) = fs::read_dir(&home_canon) {
        for entry in read_dir.filter_map(|e| e.ok()) {
            let p = entry.path();
            if !p.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.')
                || matches!(
                    name.as_str(),
                    "snap" | "Postman" | "Applications" | "Mẫu" | "docker"
                )
            {
                continue;
            }
            candidates.push(Some(p));
        }
    }

    let mut roots: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();

    for cand in candidates.drain(..).flatten() {
        if let Ok(canon) = fs::canonicalize(&cand) {
            // Không bao giờ mở thẳng gốc $HOME (vd XDG_PUBLICSHARE_DIR="$HOME/")
            if canon != home_canon
                && canon.starts_with(&home_canon)
                && canon.is_dir()
                && seen.insert(canon.clone())
            {
                roots.push(canon);
            }
        }
    }
    roots
}

fn is_excluded_dir_name(name: &str) -> bool {
    name.starts_with('.')
        || matches!(
            name,
            "target" | "node_modules" | "__pycache__" | "dist" | "build" | "venv"
        )
}

fn has_hidden_relative_component(rel: &Path) -> bool {
    rel.components().any(|c| match c {
        Component::Normal(s) => s.to_string_lossy().starts_with('.'),
        Component::ParentDir | Component::RootDir | Component::Prefix(_) => true,
        Component::CurDir => false,
    })
}

fn expand_user_path_variants(raw: &str, roots: &[PathBuf]) -> Vec<PathBuf> {
    let trimmed = raw
        .trim()
        .trim_matches(|c| c == '"' || c == '\'' || c == '`')
        .trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let normalized = trimmed.replace('\\', "/");
    let low = normalized.to_lowercase();
    let mut out = Vec::new();

    if let Some(home) = dirs::home_dir() {
        if normalized == "~" {
            out.push(home.clone());
        } else if let Some(rest) = normalized.strip_prefix("~/") {
            out.push(home.join(rest));
        } else if low.starts_with("home/") {
            let rest = &normalized[5..];
            if !rest.is_empty() {
                out.push(home.join(rest));
            }
        } else if low.starts_with("home ") {
            let rest = normalized[5..].trim();
            if !rest.is_empty() {
                out.push(home.join(rest.replace(' ', "/")));
                out.push(home.join(rest));
            }
        } else if normalized.starts_with('/') {
            let abs = PathBuf::from(&normalized);
            out.push(abs.clone());
            // Hỗ trợ trường hợp người dùng viết "/home/demo" (quên tên user) khi /home/demo không tồn tại nhưng ~/demo có tồn tại
            if let Some(rest) = low.strip_prefix("/home/") {
                let raw_rest = &normalized[6..];
                if !abs.exists() && !rest.is_empty() {
                    out.push(home.join(raw_rest));
                }
            }
        } else {
            out.push(home.join(&normalized));
            for root in roots {
                out.push(root.join(&normalized));
            }
        }
    } else {
        out.push(PathBuf::from(&normalized));
        for root in roots {
            out.push(root.join(&normalized));
        }
    }
    out
}

fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw
        .trim()
        .trim_matches(|c| c == '"' || c == '\'' || c == '`')
        .trim();
    if let Some(home) = dirs::home_dir() {
        if trimmed == "~" {
            return home;
        }
        if let Some(rest) = trimmed.strip_prefix("~/") {
            return home.join(rest);
        }
        if trimmed.len() >= 5 && trimmed[..5].eq_ignore_ascii_case("home/") {
            return home.join(&trimmed[5..]);
        }
    }
    PathBuf::from(trimmed)
}

fn is_inside_allowed_roots(
    canon_path: &Path,
    roots: &[PathBuf],
    allow_non_protected_root: bool,
) -> Option<PathBuf> {
    for root in roots {
        let root_canon = fs::canonicalize(root).unwrap_or_else(|_| root.clone());
        if canon_path == root_canon {
            if allow_non_protected_root && !is_protected_base_dir(&canon_path) {
                return Some(canon_path.to_path_buf());
            }
            continue;
        }
        if canon_path.starts_with(&root_canon) {
            if let Ok(rel) = canon_path.strip_prefix(&root_canon) {
                if !has_hidden_relative_component(rel) {
                    return Some(canon_path.to_path_buf());
                }
            }
        }
    }
    None
}

fn validate_existing_entry_in_roots(
    raw: &str,
    roots: &[PathBuf],
    allow_dir: bool,
) -> Result<(PathBuf, bool), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Đường dẫn hoặc tên tệp không được để trống.".to_string());
    }

    let candidate_paths = expand_user_path_variants(trimmed, roots);
    for cand in candidate_paths {
        if let Ok(canon) = fs::canonicalize(&cand) {
            let Ok(meta) = fs::metadata(&canon) else {
                continue;
            };
            let is_dir = meta.is_dir();
            if !meta.is_file() && !(allow_dir && is_dir) {
                if is_dir {
                    return Err(format!(
                        "'{}' là thư mục; thao tác này chỉ áp dụng cho tệp tin cụ thể.",
                        canon.display()
                    ));
                }
                continue;
            }
            if is_dir && is_protected_base_dir(&canon) {
                return Err(format!(
                    "Từ chối thao tác xóa trên thư mục gốc quan trọng '{}'.",
                    canon.display()
                ));
            }
            if let Some(valid) = is_inside_allowed_roots(&canon, roots, allow_dir && is_dir) {
                return Ok((valid, is_dir));
            }
            return Err(format!(
                "Từ chối truy cập '{}': nằm ngoài thư mục làm việc an toàn hoặc thuộc vùng ẩn/hệ thống.",
                cand.display()
            ));
        }
    }

    Err(format!("Không tìm thấy tệp hoặc thư mục '{}'.", trimmed))
}

fn validate_existing_file_in_roots(raw: &str, roots: &[PathBuf]) -> Result<PathBuf, String> {
    validate_existing_entry_in_roots(raw, roots, false).map(|(p, _)| p)
}

fn validate_target_for_create_in_roots(raw: &str, roots: &[PathBuf]) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Tên hoặc đường dẫn tệp mới không được để trống.".to_string());
    }
    if trimmed.contains("..") {
        return Err("Đường dẫn không hợp lệ (chứa '..').".to_string());
    }

    let expanded = expand_tilde(trimmed);
    let candidate = if expanded.is_absolute() {
        expanded
    } else if trimmed.contains('/') {
        let Some(home) = dirs::home_dir() else {
            return Err("Không xác định được thư mục Home.".to_string());
        };
        let home_attempt = home.join(trimmed);
        // Nếu tiền tố chưa nằm sẵn trong root (vd "notes/todo.txt"), thử đặt trong root tài liệu đầu tiên
        let in_root = roots.iter().any(|r| {
            let rc = fs::canonicalize(r).unwrap_or_else(|_| r.clone());
            home_attempt.starts_with(&rc)
        });
        if in_root {
            home_attempt
        } else if let Some(first) = preferred_docs_root(roots) {
            first.join(trimmed)
        } else {
            return Err("Không có thư mục làm việc hợp lệ.".to_string());
        }
    } else if let Some(first) = preferred_docs_root(roots) {
        first.join(trimmed)
    } else {
        return Err("Không có thư mục làm việc hợp lệ.".to_string());
    };

    let file_name = candidate
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "Tên tệp không hợp lệ.".to_string())?;
    if file_name.starts_with('.') {
        return Err("Không cho phép tạo tệp ẩn bắt đầu bằng dấu chấm ('.').".to_string());
    }

    let parent = candidate
        .parent()
        .ok_or_else(|| "Không xác định được thư mục cha của tệp.".to_string())?;

    // Cho phép tạo thư mục con bên trong root đã tồn tại, nhưng phải xác thực phần tổ tiên đã tồn tại
    let mut existing_ancestor = parent;
    while !existing_ancestor.exists() {
        existing_ancestor = existing_ancestor
            .parent()
            .ok_or_else(|| "Đường dẫn cha không hợp lệ.".to_string())?;
    }
    let ancestor_canon = fs::canonicalize(existing_ancestor)
        .map_err(|_| "Không xác thực được thư mục cha.".to_string())?;

    let matched_root = roots
        .iter()
        .find(|r| {
            let rc = fs::canonicalize(r).unwrap_or_else(|_| (*r).clone());
            ancestor_canon.starts_with(&rc)
        })
        .ok_or_else(|| {
            format!(
                "Từ chối tạo tệp ngoài các thư mục cho phép (Documents, Tài liệu, Downloads, Bản tải về, Projects...): '{}'",
                candidate.display()
            )
        })?;

    let root_canon = fs::canonicalize(matched_root).unwrap_or_else(|_| matched_root.clone());
    if let Ok(rel_parent) = parent.strip_prefix(&root_canon) {
        if has_hidden_relative_component(rel_parent) {
            return Err("Không được tạo tệp bên trong thư mục ẩn.".to_string());
        }
    } else if let Ok(rel_anc) = ancestor_canon.strip_prefix(&root_canon) {
        if has_hidden_relative_component(rel_anc) {
            return Err("Không được tạo tệp bên trong thư mục ẩn.".to_string());
        }
    }

    if !parent.exists() {
        fs::create_dir_all(parent).map_err(|e| format!("Không tạo được thư mục cha: {}", e))?;
    }
    let parent_canon =
        fs::canonicalize(parent).map_err(|e| format!("Lỗi xác thực thư mục cha: {}", e))?;
    if !parent_canon.starts_with(&root_canon) {
        return Err("Đường dẫn đích thoát ra ngoài phạm vi an toàn.".to_string());
    }

    Ok(parent_canon.join(file_name))
}

fn preferred_docs_root(roots: &[PathBuf]) -> Option<&PathBuf> {
    if let Some(docs_en) = dirs::home_dir().map(|h| h.join("Documents")) {
        if let Some(found) = roots.iter().find(|r| *r == &docs_en) {
            return Some(found);
        }
    }
    if let Some(docs_xdg) = dirs::document_dir() {
        if let Some(found) = roots.iter().find(|r| *r == &docs_xdg) {
            return Some(found);
        }
    }
    roots.first()
}

fn percent_decode_file_uri(uri: &str) -> Option<String> {
    let raw = uri.trim().strip_prefix("file://")?;
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(Ok(val)) = hex.map(|h| u8::from_str_radix(h, 16)) {
                out.push(val);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

pub fn path_to_file_uri(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut uri = String::with_capacity(raw.len() + 16);
    uri.push_str("file://");
    for &b in raw.as_bytes() {
        let keep = b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~');
        if keep {
            uri.push(b as char);
        } else {
            uri.push_str(&format!("%{:02X}", b));
        }
    }
    uri
}

/// Mở ứng dụng Thư mục (Nautilus / FileManager1) hiển thị và chọn tệp/thư mục vừa tìm thấy.
pub fn show_in_file_manager(paths: &[PathBuf]) -> bool {
    if paths.is_empty() {
        return false;
    }

    // Tránh mở hàng loạt cửa sổ: lấy mục khớp nhất (hoặc tối đa 3 tệp nếu nằm cùng thư mục cha)
    let first = paths[0].clone();
    let first_parent = first.parent().map(|p| p.to_path_buf());
    let mut selected: Vec<PathBuf> = vec![first.clone()];
    for p in paths.iter().skip(1) {
        if selected.len() >= 3 {
            break;
        }
        if !p.is_dir() && p.parent().map(|par| par.to_path_buf()) == first_parent {
            selected.push(p.clone());
        }
    }

    std::thread::spawn(move || {
        let is_single_dir = selected.len() == 1 && selected[0].is_dir();
        let method = if is_single_dir {
            "org.freedesktop.FileManager1.ShowFolders"
        } else {
            "org.freedesktop.FileManager1.ShowItems"
        };

        let uri_items: Vec<String> = selected
            .iter()
            .map(|p| {
                let u = path_to_file_uri(p).replace('\\', "\\\\").replace('\'', "\\'");
                format!("'{}'", u)
            })
            .collect();
        let gvariant_uris = format!("[{}]", uri_items.join(", "));

        let mut gd = Command::new("gdbus");
        gd.args([
            "call",
            "--session",
            "--dest",
            "org.freedesktop.FileManager1",
            "--object-path",
            "/org/freedesktop/FileManager1",
            "--method",
            method,
            &gvariant_uris,
            "",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        inject_live_env(&mut gd);
        if let Ok(st) = gd.status() {
            if st.success() {
                return;
            }
        }

        // Fallback trực tiếp Nautilus hoặc xdg-open
        let mut naut = Command::new("nautilus");
        if is_single_dir {
            naut.arg(&selected[0]);
        } else {
            naut.arg("--select").arg(&selected[0]);
        }
        naut.stdout(Stdio::null()).stderr(Stdio::null());
        inject_live_env(&mut naut);
        if naut.spawn().is_ok() {
            return;
        }

        let open_dir = if selected[0].is_dir() {
            selected[0].as_path()
        } else {
            selected[0].parent().unwrap_or(selected[0].as_path())
        };
        let mut xdg = Command::new("xdg-open");
        xdg.arg(open_dir).stdout(Stdio::null()).stderr(Stdio::null());
        inject_live_env(&mut xdg);
        let _ = xdg.spawn();
    });

    true
}

fn query_localsearch_paths(query: &str, limit: usize) -> Vec<PathBuf> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }

    let mut cmd = Command::new("localsearch");
    cmd.args(["search", "-f", "-l", &limit.max(20).to_string(), "--", q])
        .env("PAGER", "cat")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    inject_live_env(&mut cmd);

    let Ok(out) = cmd.output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }

    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(percent_decode_file_uri)
        .map(PathBuf::from)
        .collect()
}

fn score_filename_match(
    path: &Path,
    tokens: &[String],
    unaccented_tokens: &[String],
    full_norm: &str,
) -> (i32, bool) {
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    if fname.is_empty() {
        return (0, false);
    }
    let fname_unacc = strip_vietnamese_accents(&fname).to_lowercase();
    let full_path_unacc = strip_vietnamese_accents(&path.to_string_lossy()).to_lowercase();

    if tokens.is_empty() {
        return (10, true);
    }

    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    let stem_unacc = strip_vietnamese_accents(&stem).to_lowercase();

    let mut score = 0;
    if fname == full_norm || fname_unacc == full_norm || stem_unacc == full_norm {
        score += 100;
    } else if fname_unacc.contains(full_norm) {
        score += 65;
    }

    let mut matched_tokens = 0usize;
    for (tok, tok_u) in tokens.iter().zip(unaccented_tokens.iter()) {
        if fname.contains(tok) || fname_unacc.contains(tok_u) {
            score += 30;
            matched_tokens += 1;
        } else if full_path_unacc.contains(tok_u) {
            score += 12;
            matched_tokens += 1;
        } else if matches!(tok_u.as_str(), "document" | "documents" | "word")
            && (fname.ends_with(".doc") || fname.ends_with(".docx") || fname.ends_with(".odt"))
        {
            score += 20;
            matched_tokens += 1;
        }
    }

    if matched_tokens == 0 {
        return (0, false);
    }
    let all_matched = matched_tokens == tokens.len();
    if all_matched {
        score += 25;
    }
    (score, all_matched)
}

fn tokenize_search_query(query: &str) -> (Vec<String>, Vec<String>, String) {
    let lower = query.to_lowercase();
    let unacc = strip_vietnamese_accents(&lower).to_lowercase();
    let mut tokens = Vec::new();
    let mut unacc_tokens = Vec::new();
    for raw in lower.split(|c: char| !c.is_alphanumeric()) {
        let t = raw.trim();
        if t.is_empty() || matches!(t, "file" | "tep" | "tệp" | "tap" | "tập" | "tin" | "tim" | "tìm") {
            continue;
        }
        let u = strip_vietnamese_accents(t).to_lowercase();
        tokens.push(t.to_string());
        unacc_tokens.push(u);
    }
    (tokens, unacc_tokens, unacc.trim().to_string())
}

pub fn search_home_files(query: &str, limit: usize) -> Vec<FoundFile> {
    let roots = allowed_home_roots();
    search_in_roots(query, &roots, limit, true)
}

pub fn search_in_roots(
    query: &str,
    roots: &[PathBuf],
    limit: usize,
    use_localsearch: bool,
) -> Vec<FoundFile> {
    let cap = limit.clamp(1, 30);
    let (tokens, unacc_tokens, full_norm) = tokenize_search_query(query);
    let mut by_canon: HashMap<PathBuf, (FoundFile, bool)> = HashMap::new();

    let mut push_candidate = |canon: PathBuf, bonus: i32, allow_dir: bool| {
        let Ok(meta) = fs::metadata(&canon) else {
            return;
        };
        let is_dir = meta.is_dir();
        if !meta.is_file() && !(allow_dir && is_dir) {
            return;
        }
        let (base_score, all_matched) =
            score_filename_match(&canon, &tokens, &unacc_tokens, &full_norm);
        if !tokens.is_empty() && base_score == 0 && bonus == 0 {
            return;
        }
        let modified_secs = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let total_score = base_score + bonus + if is_dir { 10 } else { 0 };

        by_canon
            .entry(canon.clone())
            .and_modify(|(e, am)| {
                if total_score > e.score {
                    e.score = total_score;
                }
                *am = *am || all_matched;
            })
            .or_insert((
                FoundFile {
                    path: canon,
                    size_bytes: if is_dir { 0 } else { meta.len() },
                    modified_secs,
                    score: total_score,
                    is_dir,
                },
                all_matched,
            ));
    };

    // 1. Nguồn GNOME localsearch (tức thì cho tài liệu phổ thông, giữ tính tương thích chữ cái/nội dung)
    if use_localsearch && !tokens.is_empty() {
        let clean_q = tokens.join(" ");
        for raw_path in query_localsearch_paths(&clean_q, cap * 2) {
            if let Ok(canon) = fs::canonicalize(&raw_path) {
                if is_inside_allowed_roots(&canon, roots, true).is_some() {
                    // Cho điểm bonus nhẹ vì localsearch còn khớp cả nội dung file văn bản/PDF
                    push_candidate(canon, 20, false);
                }
            }
        }
    }

    // 2. Quét walkdir thuần Rust trong các thư mục an toàn (luôn thấy file mới tạo, thư mục tùy chọn & Projects)
    let mut visited = 0usize;
    'outer: for root in roots {
        let root_canon = fs::canonicalize(root).unwrap_or_else(|_| root.clone());
        let is_custom_top_dir = !is_protected_base_dir(&root_canon);
        let max_depth = if is_custom_top_dir { 5 } else { MAX_WALK_DEPTH };
        let walker = WalkDir::new(&root_canon)
            .max_depth(max_depth)
            .follow_links(false)
            .into_iter()
            .filter_entry(|entry| {
                if entry.depth() == 0 {
                    return true;
                }
                let name = entry.file_name().to_string_lossy();
                if entry.file_type().is_dir() {
                    !is_excluded_dir_name(&name)
                } else {
                    !name.starts_with('.')
                }
            });

        for entry in walker.filter_map(|e| e.ok()) {
            visited += 1;
            if visited > MAX_WALK_ENTRIES {
                break 'outer;
            }
            let is_dir_entry = entry.file_type().is_dir();
            if !entry.file_type().is_file() && !is_dir_entry {
                continue;
            }
            if let Ok(canon) = fs::canonicalize(entry.path()) {
                if is_dir_entry && is_protected_base_dir(&canon) {
                    continue;
                }
                if is_inside_allowed_roots(&canon, roots, true).is_some() {
                    // Với thư mục: chỉ đưa vào kết quả tìm kiếm nếu tên thư mục trùng khớp trực tiếp từ khóa
                    if is_dir_entry {
                        let (sc, _) = score_filename_match(&canon, &tokens, &unacc_tokens, &full_norm);
                        if sc >= 65 {
                            push_candidate(canon, 0, true);
                        }
                    } else {
                        push_candidate(canon, 0, false);
                    }
                }
            }
        }
    }

    let mut paired: Vec<(FoundFile, bool)> = by_canon.into_values().collect();
    if tokens.len() >= 2 && paired.iter().any(|(_, all)| *all) {
        paired.retain(|(_, all)| *all);
    }

    let mut out: Vec<FoundFile> = paired.into_iter().map(|(f, _)| f).collect();
    out.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| b.modified_secs.cmp(&a.modified_secs))
    });
    out.truncate(cap);
    out
}

pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{} B", bytes)
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn dir_summary_label(path: &Path) -> String {
    let count = fs::read_dir(path)
        .map(|rd| rd.filter_map(|e| e.ok()).count())
        .unwrap_or(0);
    if count == 0 {
        "Thư mục rỗng".to_string()
    } else {
        format!("Thư mục, {} mục bên trong", count)
    }
}

pub fn format_found_files_list(files: &[FoundFile]) -> String {
    files
        .iter()
        .enumerate()
        .map(|(i, f)| {
            if f.is_dir {
                format!(
                    "{}. [{}] {}",
                    i + 1,
                    dir_summary_label(&f.path),
                    f.path.display()
                )
            } else {
                format!(
                    "{}. {} ({})",
                    i + 1,
                    f.path.display(),
                    format_bytes(f.size_bytes)
                )
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn resolve_single_existing_file_in_roots(
    target: &str,
    roots: &[PathBuf],
    use_localsearch: bool,
) -> Result<PathBuf, String> {
    if let Ok(exact) = validate_existing_file_in_roots(target, roots) {
        return Ok(exact);
    }

    let matches = search_in_roots(target, roots, 6, use_localsearch);
    if matches.is_empty() {
        return Err(format!(
            "Không tìm thấy tệp '{}' trong các thư mục làm việc cho phép.",
            target
        ));
    }
    if matches.len() == 1 {
        return Ok(matches[0].path.clone());
    }

    // Nếu có đúng 1 tệp trùng khớp chính xác tên file, ưu tiên tệp đó
    let target_name = Path::new(target.trim())
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(target.trim())
        .to_lowercase();
    let exact_name_hits: Vec<&FoundFile> = matches
        .iter()
        .filter(|f| {
            f.path
                .file_name()
                .and_then(|s| s.to_str())
                .map(|s| s.to_lowercase() == target_name)
                .unwrap_or(false)
        })
        .collect();
    if exact_name_hits.len() == 1 {
        return Ok(exact_name_hits[0].path.clone());
    }

    Err(format!(
        "Tìm thấy nhiều tệp phù hợp với '{}'. Bạn hãy chỉ rõ đường dẫn muốn thao tác:\n{}",
        target,
        format_found_files_list(&matches)
    ))
}

pub fn read_home_file(target: &str) -> String {
    let roots = allowed_home_roots();
    read_file_in_roots(target, &roots, true)
}

pub fn read_file_in_roots(target: &str, roots: &[PathBuf], use_localsearch: bool) -> String {
    let path = match resolve_single_existing_file_in_roots(target, roots, use_localsearch) {
        Ok(p) => p,
        Err(msg) => return msg,
    };

    let Ok(meta) = fs::metadata(&path) else {
        return format!("Không đọc được thông tin tệp '{}'.", path.display());
    };
    if meta.len() > MAX_READ_BYTES {
        return format!(
            "Tệp '{}' quá lớn ({}) để đọc trực tiếp.",
            path.display(),
            format_bytes(meta.len())
        );
    }

    let Ok(bytes) = fs::read(&path) else {
        return format!("Không thể đọc nội dung tệp '{}'.", path.display());
    };
    if bytes.iter().take(2048).any(|&b| b == 0) {
        return format!(
            "Tệp '{}' là tệp nhị phân, không thể đọc dưới dạng văn bản.",
            path.display()
        );
    }

    let text = String::from_utf8_lossy(&bytes);
    let total_chars = text.chars().count();
    let preview: String = text.chars().take(MAX_READ_CHARS).collect();
    if total_chars > MAX_READ_CHARS {
        format!(
            "Nội dung tệp {} (hiển thị {}/{} ký tự đầu):\n{}",
            path.display(),
            MAX_READ_CHARS,
            total_chars,
            preview
        )
    } else {
        format!("Nội dung tệp {}:\n{}", path.display(), preview)
    }
}

pub fn create_home_file(target: &str, content: &str) -> String {
    let roots = allowed_home_roots();
    create_file_in_roots(target, content, &roots)
}

pub fn create_file_in_roots(target: &str, content: &str, roots: &[PathBuf]) -> String {
    let dest = match validate_target_for_create_in_roots(target, roots) {
        Ok(p) => p,
        Err(e) => return e,
    };

    if dest.exists() {
        return format!(
            "Tệp '{}' đã tồn tại, từ chối ghi đè. Hãy dùng chế độ sửa (append/replace/overwrite có backup .bak) hoặc chọn tên khác.",
            dest.display()
        );
    }

    match fs::write(&dest, content) {
        Ok(()) => format!("Đã tạo tệp mới thành công tại '{}'.", dest.display()),
        Err(e) => format!("Lỗi khi tạo tệp '{}': {}", dest.display(), e),
    }
}

pub fn rename_home_file(target: &str, new_name: &str) -> String {
    let roots = allowed_home_roots();
    rename_file_in_roots(target, new_name, &roots, true)
}

pub fn rename_file_in_roots(
    target: &str,
    new_name: &str,
    roots: &[PathBuf],
    use_localsearch: bool,
) -> String {
    let clean_new = new_name.trim();
    if clean_new.is_empty()
        || clean_new.contains('/')
        || clean_new.contains('\\')
        || clean_new.contains("..")
        || clean_new.starts_with('.')
    {
        return "Tên mới không hợp lệ (chỉ nhập tên tệp mới, không chứa '/', '..' hoặc bắt đầu bằng '.').".to_string();
    }

    let src = match resolve_single_existing_file_in_roots(target, roots, use_localsearch) {
        Ok(p) => p,
        Err(msg) => return msg,
    };

    let Some(parent) = src.parent() else {
        return "Không xác định được thư mục chứa tệp nguồn.".to_string();
    };
    let dest = parent.join(clean_new);

    if dest.exists() {
        return format!(
            "Không thể đổi tên thành '{}' vì tệp đích đã tồn tại (không cho phép ghi đè trùng tên).",
            dest.display()
        );
    }

    match fs::rename(&src, &dest) {
        Ok(()) => format!(
            "Đã đổi tên tệp thành công:\n- Cũ: {}\n- Mới: {}",
            src.display(),
            dest.display()
        ),
        Err(e) => format!("Lỗi khi đổi tên tệp '{}': {}", src.display(), e),
    }
}

fn make_backup_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".bak");
    PathBuf::from(os)
}

pub fn edit_home_file(
    target: &str,
    mode: &str,
    content: &str,
    old_text: Option<&str>,
) -> String {
    let roots = allowed_home_roots();
    edit_file_in_roots(target, mode, content, old_text, &roots, true)
}

pub fn edit_file_in_roots(
    target: &str,
    mode: &str,
    content: &str,
    old_text: Option<&str>,
    roots: &[PathBuf],
    use_localsearch: bool,
) -> String {
    let path = match resolve_single_existing_file_in_roots(target, roots, use_localsearch) {
        Ok(p) => p,
        Err(msg) => return msg,
    };

    let Ok(bytes) = fs::read(&path) else {
        return format!("Không thể đọc tệp '{}' để sửa.", path.display());
    };
    if bytes.iter().take(2048).any(|&b| b == 0) {
        return format!(
            "Từ chối sửa '{}': đây là tệp nhị phân.",
            path.display()
        );
    }
    let existing = String::from_utf8_lossy(&bytes).to_string();

    let updated = match mode {
        "append" => {
            if existing.is_empty() || existing.ends_with('\n') {
                format!("{}{}", existing, content)
            } else {
                format!("{}\n{}", existing, content)
            }
        }
        "overwrite" => content.to_string(),
        "replace_text" | "replace" => {
            let needle = old_text.unwrap_or("").trim();
            if needle.is_empty() {
                return "Chế độ replace_text cần cung cấp đoạn văn bản cũ (old_text).".to_string();
            }
            let count = existing.matches(needle).count();
            if count == 0 {
                return format!(
                    "Không tìm thấy đoạn văn bản '{}' trong tệp '{}'.",
                    needle,
                    path.display()
                );
            }
            if count > 1 {
                return format!(
                    "Đoạn '{}' xuất hiện {} lần trong '{}'. Hãy chỉ định đoạn dài và cụ thể hơn để tránh sửa nhầm.",
                    needle,
                    count,
                    path.display()
                );
            }
            existing.replacen(needle, content, 1)
        }
        other => {
            return format!(
                "Chế độ sửa '{}' không hợp lệ (hỗ trợ: append, replace_text, overwrite).",
                other
            )
        }
    };

    let bak_path = make_backup_path(&path);
    if let Err(e) = fs::copy(&path, &bak_path) {
        return format!(
            "Không thể tạo bản sao dự phòng '{}' trước khi sửa: {}. Đã hủy sửa tệp.",
            bak_path.display(),
            e
        );
    }

    match fs::write(&path, updated) {
        Ok(()) => format!(
            "Đã sửa tệp '{}' thành công (đã lưu bản dự phòng tại '{}').",
            path.display(),
            bak_path.display()
        ),
        Err(e) => format!("Lỗi khi ghi tệp '{}': {}", path.display(), e),
    }
}

pub fn has_pending_delete() -> bool {
    if !HAS_PENDING_DELETE.load(Ordering::Acquire) {
        return false;
    }
    let mut guard = PENDING_DELETE.lock().unwrap();
    if let Some(ref batch) = *guard {
        if batch.created_at.elapsed() <= Duration::from_secs(PENDING_DELETE_TTL_SECS)
            && !batch.entries.is_empty()
        {
            return true;
        }
    }
    *guard = None;
    HAS_PENDING_DELETE.store(false, Ordering::Release);
    false
}

pub fn request_delete_files(queries_or_paths: &[String]) -> String {
    let roots = allowed_home_roots();
    request_delete_files_in_roots(queries_or_paths, &roots, true)
}

pub fn request_delete_files_in_roots(
    queries_or_paths: &[String],
    roots: &[PathBuf],
    use_localsearch: bool,
) -> String {
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut collected: Vec<FoundFile> = Vec::new();
    let mut errors: Vec<String> = Vec::new();

    for item in queries_or_paths {
        let q = item.trim();
        if q.is_empty() {
            continue;
        }
        let low_q = q.to_lowercase();
        let is_explicit_path = q.starts_with('/')
            || q.starts_with("~/")
            || q.contains("..")
            || low_q.starts_with("home/");

        match validate_existing_entry_in_roots(q, roots, true) {
            Ok((canon, is_dir)) => {
                if seen.insert(canon.clone()) {
                    if let Ok(meta) = fs::metadata(&canon) {
                        let modified_secs = meta
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                            .map(|d| d.as_secs())
                            .unwrap_or(0);
                        collected.push(FoundFile {
                            path: canon,
                            size_bytes: if is_dir { 0 } else { meta.len() },
                            modified_secs,
                            score: 100,
                            is_dir,
                        });
                    }
                }
            }
            Err(err_msg) => {
                if is_explicit_path || err_msg.contains("Từ chối") {
                    errors.push(err_msg);
                    continue;
                }
                let hits = search_in_roots(q, roots, MAX_DELETE_BATCH, use_localsearch);
                for h in hits {
                    if seen.insert(h.path.clone()) {
                        collected.push(h);
                        if collected.len() >= MAX_DELETE_BATCH {
                            break;
                        }
                    }
                }
            }
        }
        if collected.len() >= MAX_DELETE_BATCH {
            break;
        }
    }

    if collected.is_empty() {
        if !errors.is_empty() {
            return errors.join("\n");
        }
        return "Không tìm thấy tệp hoặc thư mục hợp lệ nào để đưa vào danh sách chờ xóa."
            .to_string();
    }

    {
        let mut guard = PENDING_DELETE.lock().unwrap();
        *guard = Some(PendingDeleteBatch {
            entries: collected.clone(),
            created_turn: current_user_turn(),
            created_at: Instant::now(),
        });
        HAS_PENDING_DELETE.store(true, Ordering::Release);
    }

    let list_str = format_found_files_list(&collected);
    format!(
        "Danh sách {} mục dự kiến XÓA VĨNH VIỄN (chưa xóa):\n{}\n\nHãy kiểm tra kỹ danh sách trên. Nói \"Duyệt xóa\" để mở hộp thoại chọn mục và nhập mật khẩu sudo, hoặc nói \"Hủy xóa\" để hủy bỏ.",
        collected.len(),
        list_str
    )
}

pub fn cancel_pending_delete() -> String {
    let mut guard = PENDING_DELETE.lock().unwrap();
    HAS_PENDING_DELETE.store(false, Ordering::Release);
    if guard.take().is_some() {
        "Đã hủy danh sách chờ xóa tệp. Không có tệp nào bị xóa.".to_string()
    } else {
        "Hiện không có yêu cầu xóa tệp nào đang chờ duyệt.".to_string()
    }
}

fn has_graphical_session() -> bool {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some() {
        return true;
    }
    let mut probe = Command::new("true");
    inject_live_env(&mut probe);
    probe
        .get_envs()
        .any(|(k, v)| v.is_some() && (k == "WAYLAND_DISPLAY" || k == "DISPLAY"))
}

pub fn confirm_pending_delete(selected_indices: Option<&[usize]>) -> String {
    let candidates = {
        let mut guard = PENDING_DELETE.lock().unwrap();
        let Some(batch) = guard.as_ref() else {
            return "Hiện không có danh sách tệp chờ xóa. Hãy yêu cầu tìm hoặc xóa tệp trước."
                .to_string();
        };

        if batch.created_at.elapsed() > Duration::from_secs(PENDING_DELETE_TTL_SECS) {
            *guard = None;
            HAS_PENDING_DELETE.store(false, Ordering::Release);
            return "Danh sách chờ xóa đã quá hạn, vui lòng yêu cầu lại để đảm bảo an toàn."
                .to_string();
        }

        if batch.created_turn >= current_user_turn() {
            return "Từ chối xóa tự động trong cùng một lượt: hãy hiển thị danh sách cho người dùng duyệt và xác nhận ở lượt kế tiếp."
                .to_string();
        }

        let filtered: Vec<FoundFile> = match selected_indices {
            Some(indices) if !indices.is_empty() => {
                let mut picked = Vec::new();
                for &idx in indices {
                    if idx == 0 || idx > batch.entries.len() {
                        return format!(
                            "Số thứ tự {} không hợp lệ (danh sách hiện có từ 1 đến {}).",
                            idx,
                            batch.entries.len()
                        );
                    }
                    let item = &batch.entries[idx - 1];
                    if !picked.iter().any(|p: &FoundFile| p.path == item.path) {
                        picked.push(item.clone());
                    }
                }
                picked
            }
            _ => batch.entries.clone(),
        };

        // Giải phóng batch ngay khi chuyển qua bước duyệt cuối để tránh bấm nhầm lặp lại
        *guard = None;
        HAS_PENDING_DELETE.store(false, Ordering::Release);
        filtered
    };

    if candidates.is_empty() {
        return "Không có tệp nào được chọn để xóa.".to_string();
    }

    let roots = allowed_home_roots();
    let allowed_map: HashMap<PathBuf, bool> = candidates
        .iter()
        .filter_map(|e| {
            let p = e.path.to_string_lossy().to_string();
            validate_existing_entry_in_roots(&p, &roots, e.is_dir).ok()
        })
        .collect();

    if allowed_map.is_empty() {
        return "Các mục trong danh sách chờ không còn tồn tại hoặc không hợp lệ.".to_string();
    }

    let approved_paths: Vec<PathBuf> = if has_graphical_session() {
        let mut z = Command::new("zenity");
        z.args([
            "--list",
            "--checklist",
            "--modal",
            "--width=860",
            "--height=420",
            "--timeout=75",
            "--title=Duyệt danh sách XÓA VĨNH VIỄN",
            "--text=Đánh dấu các mục bạn đồng ý xóa vĩnh viễn (bước tiếp theo sẽ yêu cầu nhập mật khẩu sudo):",
            "--ok-label=Duyệt & Nhập mật khẩu",
            "--cancel-label=Hủy bỏ",
            "--column=Xóa",
            "--column=STT",
            "--column=Phân loại / Kích thước",
            "--column=Đường dẫn đầy đủ",
            "--print-column=4",
            "--separator=\n",
        ]);
        for (idx, entry) in candidates.iter().enumerate() {
            let Some(&is_dir) = allowed_map.get(&entry.path) else {
                continue;
            };
            z.arg("TRUE");
            z.arg(format!("{}", idx + 1));
            z.arg(if is_dir {
                dir_summary_label(&entry.path)
            } else {
                format_bytes(entry.size_bytes)
            });
            z.arg(entry.path.to_string_lossy().to_string());
        }
        inject_live_env(&mut z);

        let Ok(z_out) = z.output() else {
            return "Không thể mở hộp thoại duyệt (zenity). Đã hủy thao tác xóa.".to_string();
        };
        if !z_out.status.success() {
            return "Bạn đã hủy duyệt danh sách xóa. Không có mục nào bị xóa.".to_string();
        }

        let mut picked = Vec::new();
        for line in String::from_utf8_lossy(&z_out.stdout).lines() {
            let p = PathBuf::from(line.trim());
            if let Ok(canon) = fs::canonicalize(&p) {
                if allowed_map.contains_key(&canon) && !picked.contains(&canon) {
                    picked.push(canon);
                }
            }
        }
        if picked.is_empty() {
            return "Bạn không chọn mục nào trong danh sách. Không có mục nào bị xóa.".to_string();
        }

        let has_dirs = picked.iter().any(|p| allowed_map.get(p).copied().unwrap_or(false));
        let mut pk = Command::new("pkexec");
        pk.arg("rm").arg(if has_dirs { "-rf" } else { "-f" }).arg("--");
        for p in &picked {
            pk.arg(p);
        }
        inject_live_env(&mut pk);

        let Ok(pk_out) = pk.output() else {
            return "Không thể gọi hộp thoại xác thực mật khẩu hệ thống (pkexec). Chưa có mục nào bị xóa."
                .to_string();
        };
        if !pk_out.status.success() {
            return "Xác thực mật khẩu sudo bị hủy hoặc không thành công. Không có mục nào bị xóa."
                .to_string();
        }
        picked
    } else if io::stdin().is_terminal() {
        let valid_vec: Vec<PathBuf> = candidates
            .iter()
            .filter(|e| allowed_map.contains_key(&e.path))
            .map(|e| e.path.clone())
            .collect();
        println!("\n⚠️ XÁC NHẬN XÓA VĨNH VIỄN CÁC MỤC SAU:");
        for (i, p) in valid_vec.iter().enumerate() {
            println!("  {}. {}", i + 1, p.display());
        }
        print!("Nhập 'YES' để đồng ý và chuyển sang bước nhập mật khẩu sudo: ");
        let _ = io::stdout().flush();
        let mut line = String::new();
        if io::stdin().read_line(&mut line).is_err() || line.trim() != "YES" {
            return "Đã hủy thao tác xóa trên terminal. Không có mục nào bị xóa.".to_string();
        }
        let has_dirs = valid_vec.iter().any(|p| allowed_map.get(p).copied().unwrap_or(false));
        let mut s = Command::new("sudo");
        s.arg("-k").arg("rm").arg(if has_dirs { "-rf" } else { "-f" }).arg("--");
        for p in &valid_vec {
            s.arg(p);
        }
        match s.status() {
            Ok(st) if st.success() => valid_vec,
            _ => {
                return "Xác thực mật khẩu sudo không thành công. Không có mục nào bị xóa."
                    .to_string()
            }
        }
    } else {
        return "Không có phiên đồ họa hay terminal tương tác để bạn duyệt và nhập mật khẩu sudo. Đã hủy thao tác xóa."
            .to_string();
    };

    let deleted_list: Vec<String> = approved_paths
        .iter()
        .filter(|p| !p.exists())
        .map(|p| p.display().to_string())
        .collect();
    if deleted_list.is_empty() {
        "Mục vẫn còn tồn tại sau lệnh xóa; vui lòng kiểm tra lại quyền truy cập.".to_string()
    } else {
        format!(
            "Đã xác thực mật khẩu và xóa vĩnh viễn thành công {} mục:\n{}",
            deleted_list.len(),
            deleted_list
                .iter()
                .enumerate()
                .map(|(i, p)| format!("{}. {}", i + 1, p))
                .collect::<Vec<_>>()
                .join("\n")
        )
    }
}

fn clean_file_cmd_target(raw: &str) -> String {
    let mut s = raw
        .trim()
        .trim_matches(|c| c == '"' || c == '\'' || c == '`' || c == '.' || c == ',')
        .trim()
        .to_string();
    let suffixes = [
        " giúp tôi nhé",
        " giúp mình nhé",
        " giúp tôi",
        " giúp mình",
        " cho tôi",
        " cho mình",
        " trên máy tính",
        " trong máy tính",
        " trong thư mục cá nhân",
        " trong thư mục home",
        " trên máy",
        " của tôi",
        " lên đi",
        " lên nhé",
        " lên",
        " đi nhé",
        " đi",
        " nhé",
        " nha",
        " với",
        " ạ",
    ];
    loop {
        let low = s.to_lowercase();
        let mut stripped = false;
        for suf in suffixes {
            if low.ends_with(suf) {
                let keep_len = s.len().saturating_sub(suf.len());
                s = s[..keep_len].trim().to_string();
                stripped = true;
                break;
            }
        }
        if !stripped {
            break;
        }
    }
    s
}

fn normalize_home_shorthand(raw: &str) -> String {
    let t = raw.trim();
    let low = t.to_lowercase();
    if low.starts_with("home ") {
        let tail = t[5..].trim();
        if !tail.is_empty() && !tail.contains('/') {
            let candidate = format!("home/{}", tail.replace(' ', "/"));
            let roots = allowed_home_roots();
            if validate_existing_entry_in_roots(&candidate, &roots, true).is_ok() {
                return candidate;
            }
            let flat_cand = format!("home/{}", tail);
            if validate_existing_entry_in_roots(&flat_cand, &roots, true).is_ok() {
                return flat_cand;
            }
        }
    }
    t.to_string()
}

/// Xử lý xác định (Fast-Path) các lệnh tìm/hiển thị tệp & thư mục, đổi tên trực tiếp, và yêu cầu xóa tệp/thư mục.
pub fn handle_fast_file_command(t: &str, dry_run: bool) -> Option<String> {
    let low = t.to_lowercase();
    let blocked_domains = [
        "hẹn giờ",
        "báo thức",
        "đếm ngược",
        "cổng",
        "port",
        "ghi chú",
        "google",
        "youtube",
        "quản lý tệp",
    ];
    if blocked_domains.iter().any(|&b| low.contains(b)) {
        return None;
    }

    // 1. Yêu cầu xóa tệp hoặc thư mục rõ ràng -> luôn tạo danh sách chờ + hỏi duyệt + mật khẩu sudo
    let delete_prefixes = [
        "hãy xóa file ",
        "hãy xoá file ",
        "xóa file ",
        "xoá file ",
        "xóa tệp ",
        "xoá tệp ",
        "xóa tập tin ",
        "xóa thư mục ",
        "xoá thư mục ",
        "xóa folder ",
        "xoá folder ",
    ];
    let mut del_target: Option<String> = None;
    for pref in delete_prefixes {
        if let Some(rest) = low.strip_prefix(pref) {
            let start = low.len() - rest.len();
            del_target = Some(clean_file_cmd_target(&t[start..]));
            break;
        }
    }
    if del_target.is_none() {
        for pref in ["hãy xóa ", "hãy xoá ", "xóa ", "xoá "] {
            if let Some(rest) = low.strip_prefix(pref) {
                let start = low.len() - rest.len();
                let cand = clean_file_cmd_target(&t[start..]);
                let clow = cand.to_lowercase();
                if clow.starts_with("home/")
                    || clow.starts_with("home ")
                    || clow.starts_with("~/")
                    || clow.starts_with('/')
                    || [".txt", ".md", ".pdf", ".doc", ".docx", ".php", ".sql", ".rs", ".json", ".bak"]
                        .iter()
                        .any(|ext| clow.ends_with(ext))
                {
                    del_target = Some(cand);
                }
                break;
            }
        }
    }
    if let Some(target_raw) = del_target {
        if !target_raw.is_empty() {
            if dry_run {
                return Some(format!(
                    "Đã đưa '{}' vào danh sách chờ duyệt xóa (cần xác nhận và mật khẩu sudo).",
                    target_raw
                ));
            }
            let normalized = normalize_home_shorthand(&target_raw);
            return Some(request_delete_files(&[normalized]));
        }
    }

    // 2. Đổi tên tệp nhanh kiểu "đổi tên file A thành B"
    for prefix in [
        "đổi tên file ",
        "đổi tên tệp ",
        "đổi tên tập tin ",
        "hãy đổi tên file ",
        "hãy đổi tên tệp ",
    ] {
        if let Some(rest) = low.strip_prefix(prefix) {
            let start = low.len() - rest.len();
            let tail = &t[start..];
            if let Some((src_part, dst_part)) = tail.split_once(" thành ").or_else(|| tail.split_once(" sang ")) {
                let src = normalize_home_shorthand(&clean_file_cmd_target(src_part));
                let dst = clean_file_cmd_target(dst_part);
                if !src.is_empty() && !dst.is_empty() {
                    if dry_run {
                        return Some(format!("Đã đổi tên '{}' thành '{}'.", src, dst));
                    }
                    return Some(rename_home_file(&src, &dst));
                }
            }
        }
    }

    // 3. Tìm / Hiển thị tệp hoặc thư mục (tự động mở ứng dụng Thư mục Nautilus hiển thị)
    let needs_deep_reasoning = [
        "tóm tắt",
        "giải thích",
        "dịch",
        "so sánh",
        "sửa",
        "thay thế",
        "nối thêm",
        "đọc nội dung",
        "xem nội dung",
        "có gì bên trong",
        "kỹ năng gì",
    ]
    .iter()
    .any(|&kw| low.contains(kw));
    if needs_deep_reasoning {
        return None;
    }

    let search_prefixes = [
        "tìm kiếm file ",
        "tìm kiếm tệp ",
        "tìm file ",
        "tìm tệp ",
        "tìm tập tin ",
        "tìm thư mục ",
        "tìm folder ",
        "show file ",
        "số file ",
        "hiện file ",
        "hiển thị file ",
        "hiển thị thư mục ",
        "mở thư mục ",
        "mở folder ",
        "mở file ",
        "mở tệp ",
    ];
    for pref in search_prefixes {
        if let Some(rest) = low.strip_prefix(pref) {
            let start = low.len() - rest.len();
            let raw_q = clean_file_cmd_target(&t[start..]);
            if raw_q.is_empty() {
                return None;
            }
            if dry_run {
                return Some(format!(
                    "Đã tìm '{}' và mở ứng dụng Thư mục hiển thị cho bạn.",
                    raw_q
                ));
            }

            let normalized = normalize_home_shorthand(&raw_q);
            let roots = allowed_home_roots();
            if let Ok((exact_path, is_dir)) = validate_existing_entry_in_roots(&normalized, &roots, true) {
                show_in_file_manager(&[exact_path.clone()]);
                if is_dir {
                    return Some(format!(
                        "Đã mở ứng dụng Thư mục tại '{}' ({}).",
                        exact_path.display(),
                        dir_summary_label(&exact_path)
                    ));
                }
                return Some(format!(
                    "Đã mở ứng dụng Thư mục hiển thị tệp '{}'.",
                    exact_path.display()
                ));
            }

            let hits = search_in_roots(&normalized, &roots, 8, true);
            if hits.is_empty() {
                return Some(format!(
                    "Không tìm thấy tệp hay thư mục phù hợp với '{}' trong các thư mục của bạn.",
                    raw_q
                ));
            }
            let open_targets: Vec<PathBuf> = hits.iter().map(|h| h.path.clone()).collect();
            show_in_file_manager(&open_targets);
            return Some(format!(
                "Tìm thấy {} mục phù hợp và đã mở ứng dụng Thư mục hiển thị:\n{}",
                hits.len(),
                format_found_files_list(&hits)
            ));
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_sandbox(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "voice_ai_test_{}_{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Documents")).unwrap();
        dir
    }

    #[test]
    fn test_sandbox_search_create_rename_edit_and_backup() {
        let base = temp_sandbox("files_ops");
        let docs = fs::canonicalize(base.join("Documents")).unwrap();
        let roots = vec![docs.clone()];

        // 1. Tạo file mới thành công, từ chối ghi đè nếu đã tồn tại
        let res_create = create_file_in_roots(
            &docs.join("Báo cáo tuần.md").to_string_lossy(),
            "# Tiêu đề\nNội dung ban đầu",
            &roots,
        );
        assert!(res_create.contains("thành công"), "Got: {}", res_create);

        let res_dup = create_file_in_roots(
            &docs.join("Báo cáo tuần.md").to_string_lossy(),
            "Ghi đè",
            &roots,
        );
        assert!(res_dup.contains("từ chối ghi đè"), "Got: {}", res_dup);

        // 2. Tìm kiếm tiếng Việt không dấu & khớp tách đuôi mở rộng
        let found = search_in_roots("bao cao tuan", &roots, 5, false);
        assert_eq!(found.len(), 1);
        assert!(found[0].path.ends_with("Báo cáo tuần.md"));

        let _ = create_file_in_roots(&docs.join("Nguyen-Ngoc-Tu-CV_intern.pdf").to_string_lossy(), "pdf", &roots);
        let _ = create_file_in_roots(&docs.join("other_report.pdf").to_string_lossy(), "pdf", &roots);
        let found_cv = search_in_roots("CV.pdf", &roots, 5, false);
        assert_eq!(found_cv.len(), 1);
        assert!(found_cv[0].path.ends_with("Nguyen-Ngoc-Tu-CV_intern.pdf"));

        // 3. Sửa tệp tạo bản sao .bak
        let res_edit = edit_file_in_roots(
            "Báo cáo tuần.md",
            "replace_text",
            "Nội dung đã cập nhật",
            Some("Nội dung ban đầu"),
            &roots,
            false,
        );
        assert!(res_edit.contains(".bak"), "Got: {}", res_edit);
        let bak_content = fs::read_to_string(docs.join("Báo cáo tuần.md.bak")).unwrap();
        assert!(bak_content.contains("Nội dung ban đầu"));
        let new_content = fs::read_to_string(docs.join("Báo cáo tuần.md")).unwrap();
        assert!(new_content.contains("Nội dung đã cập nhật"));

        // 4. Đổi tên và cấm ghi đè trùng tên
        let res_ren = rename_file_in_roots("Báo cáo tuần.md", "bao_cao_v2.md", &roots, false);
        assert!(res_ren.contains("bao_cao_v2.md"), "Got: {}", res_ren);
        let _ = create_file_in_roots(&docs.join("existing.md").to_string_lossy(), "keep", &roots);
        let res_ren_collide = rename_file_in_roots("bao_cao_v2.md", "existing.md", &roots, false);
        assert!(
            res_ren_collide.contains("đã tồn tại"),
            "Got: {}",
            res_ren_collide
        );

        // 5. Chặn đường dẫn ẩn và ngoài phạm vi
        let res_hidden = create_file_in_roots(&docs.join(".secret").to_string_lossy(), "x", &roots);
        assert!(res_hidden.contains("tệp ẩn"), "Got: {}", res_hidden);
        let res_escape = validate_existing_file_in_roots("/etc/passwd", &roots);
        assert!(res_escape.is_err());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_cross_turn_delete_confirmation_lock() {
        let base = temp_sandbox("delete_lock");
        let docs = fs::canonicalize(base.join("Documents")).unwrap();
        let roots = vec![docs.clone()];
        let target = docs.join("nhap_cu.txt");
        fs::write(&target, "delete me").unwrap();

        let _ = advance_user_turn();
        let req_msg = request_delete_files_in_roots(&["nhap_cu.txt".to_string()], &roots, false);
        assert!(req_msg.contains("Duyệt xóa"), "Got: {}", req_msg);
        assert!(has_pending_delete());

        // Cấm confirm ngay trong cùng 1 lượt của AI
        let same_turn = confirm_pending_delete(None);
        assert!(same_turn.contains("cùng một lượt"), "Got: {}", same_turn);
        assert!(target.exists(), "File must not be deleted!");

        let cancel_msg = cancel_pending_delete();
        assert!(cancel_msg.contains("Đã hủy"), "Got: {}", cancel_msg);
        assert!(!has_pending_delete());

        // Kiểm tra stage thư mục tùy chọn trong sandbox (allow_dir)
        let custom_dir = fs::canonicalize(&base).unwrap().join("demo_dir");
        fs::create_dir_all(&custom_dir).unwrap();
        let dir_roots = vec![fs::canonicalize(&custom_dir).unwrap()];
        let dir_req = request_delete_files_in_roots(
            &[custom_dir.to_string_lossy().to_string()],
            &dir_roots,
            false,
        );
        assert!(dir_req.contains("Thư mục rỗng"), "Got: {}", dir_req);
        let _ = cancel_pending_delete();

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_home_shorthand_and_uri_encoding() {
        let uri = path_to_file_uri(Path::new("/home/ngoctu/Tài liệu/Cá nhân/CV 2026.pdf"));
        assert_eq!(
            uri,
            "file:///home/ngoctu/T%C3%A0i%20li%E1%BB%87u/C%C3%A1%20nh%C3%A2n/CV%202026.pdf"
        );

        let variants = expand_user_path_variants("home/demo", &[]);
        if let Some(home) = dirs::home_dir() {
            assert!(variants.contains(&home.join("demo")));
        }

        // Chặn xóa các thư mục gốc quan trọng kể cả khi truyền thẳng đường dẫn
        let roots = allowed_home_roots();
        if let Some(docs) = dirs::document_dir() {
            let err = validate_existing_entry_in_roots(&docs.to_string_lossy(), &roots, true);
            assert!(err.is_err(), "Should reject deleting root XDG Documents dir");
        }
    }
}
