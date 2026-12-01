use crate::tools::system::is_hyprland;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use walkdir::WalkDir;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopApp {
    pub name: String,
    pub exec: String,
    pub icon: String,
    pub desktop_file: PathBuf,
    #[serde(default)]
    pub name_vi: Option<String>,
}

pub type AppIndex = HashMap<String, DesktopApp>;

pub fn build_app_index() -> AppIndex {
    let mut index = HashMap::new();
    let mut search_dirs = vec![
        PathBuf::from("/usr/share/applications"),
        PathBuf::from("/usr/local/share/applications"),
        PathBuf::from("/var/lib/snapd/desktop/applications"),
        PathBuf::from("/var/lib/flatpak/exports/share/applications"),
    ];

    if let Some(home) = dirs::home_dir() {
        search_dirs.push(home.join(".local/share/applications"));
        search_dirs.push(home.join(".local/share/flatpak/exports/share/applications"));
    }

    for dir in search_dirs {
        if !dir.exists() {
            continue;
        }
        for entry in WalkDir::new(&dir).into_iter().filter_map(|e| e.ok()) {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("desktop") {
                if let Some(app) = parse_desktop_file(path) {
                    let key = app.name.to_lowercase();
                    index.entry(key).or_insert_with(|| app.clone());

                    if let Some(ref vi) = app.name_vi {
                        index.entry(vi.to_lowercase()).or_insert_with(|| app.clone());
                    }

                    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                        let stem_key = stem.to_lowercase();
                        index.entry(stem_key.clone()).or_insert_with(|| app.clone());
                        if let Some((_, tail)) = stem_key.rsplit_once('.') {
                            if tail.len() >= 2 {
                                index.entry(tail.to_string()).or_insert_with(|| app.clone());
                            }
                        }
                    }
                }
            }
        }
    }

    index
}

fn parse_desktop_file(path: &Path) -> Option<DesktopApp> {
    let content = fs::read_to_string(path).ok()?;
    let mut in_desktop_entry = false;
    let mut name = None;
    let mut name_vi = None;
    let mut exec = None;
    let mut icon = String::new();
    let mut no_display = false;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed == "[Desktop Entry]" {
            in_desktop_entry = true;
            continue;
        } else if trimmed.starts_with('[') && in_desktop_entry {
            break;
        }

        if in_desktop_entry {
            if let Some((k, v)) = trimmed.split_once('=') {
                let k = k.trim();
                let v = v.trim();
                match k {
                    "Name" if name.is_none() => name = Some(v.to_string()),
                    "Name[vi]" => name_vi = Some(v.to_string()),
                    "Exec" if exec.is_none() => {
                        let clean_exec = v
                            .split_whitespace()
                            .filter(|arg| !arg.starts_with('%'))
                            .collect::<Vec<_>>()
                            .join(" ");
                        exec = Some(clean_exec);
                    }
                    "Icon" if icon.is_empty() => icon = v.to_string(),
                    "NoDisplay" if v.eq_ignore_ascii_case("true") => no_display = true,
                    _ => {}
                }
            }
        }
    }

    if no_display {
        return None;
    }

    Some(DesktopApp {
        name: name?,
        exec: exec?,
        icon,
        desktop_file: path.to_path_buf(),
        name_vi,
    })
}

pub fn is_browser_query(q: &str) -> bool {
    let clean = q
        .trim()
        .trim_start_matches("ứng dụng ")
        .trim_start_matches("phần mềm ")
        .trim_start_matches("app ")
        .trim();
    matches!(
        clean,
        "trình duyệt"
            | "trình duyệt web"
            | "trình duật"
            | "trình duyet"
            | "trình dượt"
            | "trình duột"
            | "trình lướt web"
            | "browser"
            | "web browser"
            | "webbrowser"
            | "web"
            | "internet"
            | "duyệt web"
            | "lướt web"
            | "lên mạng"
            | "vào mạng"
    )
}

static DEFAULT_BROWSER_STEM: OnceLock<Option<String>> = OnceLock::new();

fn cached_default_browser_stem() -> Option<&'static str> {
    DEFAULT_BROWSER_STEM
        .get_or_init(|| {
            Command::new("xdg-settings")
                .args(["get", "default-web-browser"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| {
                    String::from_utf8_lossy(&o.stdout)
                        .trim()
                        .to_lowercase()
                        .trim_end_matches(".desktop")
                        .to_string()
                })
                .filter(|s| !s.is_empty())
        })
        .as_deref()
}

pub fn find_installed_browser<'a>(index: &'a AppIndex) -> Option<&'a DesktopApp> {
    // 1. Tra cứu trình duyệt mặc định hệ thống (đã cache OnceLock -> 0 µs từ lần thứ 2)
    if let Some(stem) = cached_default_browser_stem() {
        if let Some(app) = index.get(stem) {
            return Some(app);
        }
        if let Some((first, _)) = stem.split_once('_') {
            if let Some(app) = index.get(first) {
                return Some(app);
            }
        }
        if let Some((first, _)) = stem.split_once('-') {
            if let Some(app) = index.get(first) {
                return Some(app);
            }
        }
    }

    // 2. Danh sách ưu tiên các trình duyệt phổ biến
    let browser_candidates = [
        "firefox",
        "firefox_firefox",
        "google chrome",
        "google-chrome",
        "chrome",
        "brave",
        "brave-browser",
        "microsoft-edge",
        "edge",
        "chromium",
        "chromium-browser",
        "opera",
        "cốc cốc",
    ];

    for key in browser_candidates {
        if let Some(app) = index.get(key) {
            return Some(app);
        }
    }

    // 3. Quét trong index app nào có Exec hoặc tên chứa browser/firefox/chrome
    for (name, app) in index.iter() {
        let n = name.to_lowercase();
        if n.contains("firefox") || n.contains("chrome") || n.contains("browser") {
            return Some(app);
        }
    }

    None
}

pub fn match_app<'a>(query: &str, index: &'a AppIndex) -> Option<&'a DesktopApp> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return None;
    }

    // 0. Nhận diện truy vấn mở trình duyệt web chung
    if is_browser_query(&q) {
        if let Some(browser) = find_installed_browser(index) {
            return Some(browser);
        }
    }

    // 1. Khớp chính xác theo key index (bao gồm name, name[vi], stem)
    if let Some(app) = index.get(&q) {
        return Some(app);
    }

    // 2. Mở rộng aliases phổ biến trên Linux & Việt hóa
    let alias_target = match q.as_str() {
        "vs code" | "vscode" | "visual studio code" | "code" => "visual studio code",
        "terminal" | "terminal emulator" | "bàn điều khiển" | "dòng lệnh" | "bash" | "ptyxis" => "terminal",
        "chrome" | "google chrome" => "google chrome",
        "firefox" | "cáo lửa" => "firefox",
        "zalo" => "zalo",
        "spotify" | "spotfy" => "spotify",
        "telegram" => "telegram",
        "cài đặt" | "cấu hình" | "setting" | "settings" | "thiết lập" => "gnome-control-center",
        "quản lý tệp" | "quản lý file" | "tệp" | "tập tin" | "file" | "files" | "thư mục" | "nautilus" => "nautilus",
        "máy tính" | "máy tính bỏ túi" | "calculator" | "calc" => "calculator",
        "soạn thảo" | "ghi chú" | "text editor" | "gedit" | "gnome-text-editor" => "text editor",
        "discord" => "discord",
        "vlc" | "xem phim" => "vlc",
        "obs" | "obs studio" => "obs",
        "postman" => "postman",
        "intellij" | "idea" | "intellij idea" => "intellij",
        "android studio" => "android studio",
        "obsidian" => "obsidian",
        "steam" => "steam",
        "brave" => "brave",
        "dbeaver" | "dbeaver-ce" | "cơ sở dữ liệu" | "database" => "dbeaver-ce",
        "onlyoffice" | "office" | "word" | "excel" | "văn phòng" => "onlyoffice",
        "lm studio" | "lmstudio" => "lm studio",
        "aula" | "bàn phím aula" | "f75" | "aula f75" => "aula studio",
        "antigravity" => "antigravity",
        "kitty" => "kitty",
        _ => &q,
    };

    if let Some(app) = index.get(alias_target) {
        return Some(app);
    }

    // 3. Khớp tiền tố hoặc chứa chuỗi (contains) — bỏ qua package ID dạng RDNS (vd: io.github.foo.cpu-x)
    if q.len() >= 2 {
        for (name, app) in index.iter() {
            if name.contains('.') {
                continue;
            }
            if name == alias_target || name.contains(&q) || name.contains(alias_target) {
                return Some(app);
            }
        }
    }

    // 4. Fallback trình duyệt trước khi làm mờ: nếu gọi trình duyệt cụ thể chưa cài -> mở trình duyệt mặc định
    if matches!(
        q.as_str(),
        "chrome" | "google chrome" | "brave" | "edge" | "microsoft edge" | "cốc cốc" | "coc coc" | "opera"
    ) {
        if let Some(browser) = find_installed_browser(index) {
            return Some(browser);
        }
    }

    // 5. Mờ nâng cao với Sorensen-Dice similarity (>= 0.78)
    let mut best_match: Option<(&DesktopApp, f64)> = None;
    for (name, app) in index.iter() {
        if name.contains('.') {
            continue;
        }
        let sim = strsim::sorensen_dice(&q, name);
        if sim >= 0.78 {
            if let Some((_, best_sim)) = best_match {
                if sim > best_sim {
                    best_match = Some((app, sim));
                }
            } else {
                best_match = Some((app, sim));
            }
        }
    }

    if let Some((app, _)) = best_match {
        return Some(app);
    }

    None
}

pub fn find_app_in_text<'a>(text: &str, index: &'a AppIndex) -> Option<&'a DesktopApp> {
    let lower = text.to_lowercase();
    for (name, app) in index.iter() {
        if name.contains('.') || name.len() < 3 {
            continue;
        }
        if lower.contains(name) {
            return Some(app);
        }
    }
    None
}

static CACHED_LIVE_ENV: OnceLock<Vec<(String, String)>> = OnceLock::new();

fn fetch_live_env() -> Vec<(String, String)> {
    let mut vars = Vec::new();
    if let Ok(out) = Command::new("systemctl")
        .args(["--user", "show-environment"])
        .output()
    {
        if out.status.success() {
            let out_str = String::from_utf8_lossy(&out.stdout);
            for line in out_str.lines() {
                if let Some((k, v)) = line.split_once('=') {
                    if matches!(
                        k,
                        "DISPLAY"
                            | "WAYLAND_DISPLAY"
                            | "XAUTHORITY"
                            | "DBUS_SESSION_BUS_ADDRESS"
                            | "XDG_RUNTIME_DIR"
                            | "XDG_CURRENT_DESKTOP"
                    ) {
                        vars.push((k.to_string(), v.to_string()));
                    }
                }
            }
        }
    }
    vars
}

pub(crate) fn inject_live_env(cmd: &mut Command) {
    let vars = CACHED_LIVE_ENV.get_or_init(|| {
        let fetched = fetch_live_env();
        if fetched.iter().any(|(k, _)| k == "DISPLAY" || k == "WAYLAND_DISPLAY") {
            fetched
        } else {
            fetch_live_env()
        }
    });
    for (k, v) in vars {
        cmd.env(k, v);
    }
}

fn resolve_binary_candidate(bin: &str) -> String {
    if let Some(rest) = bin.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest).to_string_lossy().into_owned();
        }
    }
    bin.to_string()
}

fn find_binary_fast(bin: &str) -> bool {
    let resolved = resolve_binary_candidate(bin);
    if resolved.starts_with('/') {
        return Path::new(&resolved).exists();
    }
    let common_dirs = ["/usr/bin", "/usr/local/bin", "/snap/bin"];
    if common_dirs.iter().any(|d| Path::new(d).join(&resolved).exists()) {
        return true;
    }
    Command::new("which")
        .arg(&resolved)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn try_launch_known_binary(target: &str) -> Option<String> {
    let t = target.trim().to_lowercase();
    let candidates: &[&str] = match t.as_str() {
        "trình duyệt" | "trình duyệt web" | "trình duật" | "trình duyet" | "trình dượt" | "browser" | "web" | "web browser" => {
            &["firefox", "x-www-browser", "google-chrome", "brave-browser", "chromium"]
        }
        "firefox" | "cáo lửa" => &["firefox", "x-www-browser"],
        "chrome" | "google chrome" => &["google-chrome", "google-chrome-stable", "chromium", "firefox", "x-www-browser"],
        "brave" => &["brave-browser", "brave", "firefox", "x-www-browser"],
        "edge" | "microsoft edge" => &["microsoft-edge", "microsoft-edge-stable", "firefox", "x-www-browser"],
        "cốc cốc" | "coc coc" => &["coccoc", "coccoc-browser", "firefox", "x-www-browser"],
        "spotify" | "spotfy" => &["spotify"],
        "code" | "vscode" | "vs code" | "visual studio code" => &["code"],
        "terminal" | "terminal emulator" | "bàn điều khiển" | "dòng lệnh" | "bash" => {
            &["ptyxis", "gnome-terminal", "kitty", "xterm"]
        }
        "cài đặt" | "cấu hình" | "settings" | "gnome-control-center" => &["gnome-control-center"],
        "quản lý tệp" | "quản lý file" | "tệp" | "files" | "nautilus" => &["nautilus"],
        "calculator" | "máy tính" | "máy tính bỏ túi" => &["gnome-calculator", "kcalc"],
        "text editor" | "soạn thảo" | "ghi chú" | "gedit" => &["gnome-text-editor", "gedit", "kate"],
        "dbeaver" | "dbeaver-ce" | "cơ sở dữ liệu" => &["dbeaver", "/usr/share/dbeaver-ce/dbeaver"],
        "onlyoffice" | "office" | "word" | "excel" => &[
            "/snap/bin/onlyoffice-desktopeditors",
            "onlyoffice-desktopeditors",
            "libreoffice",
        ],
        "lm studio" | "lmstudio" => &[
            "~/Applications/LM-Studio.AppImage",
            "lmstudio",
        ],
        "aula" | "aula studio" | "bàn phím aula" | "f75" => &["aula-studio", "/usr/local/bin/f75"],
        "postman" => &["/opt/postman/Postman", "postman"],
        "intellij" | "idea" => &["/opt/intellij-idea-ultimate/bin/idea.sh", "idea"],
        "android studio" => &["/opt/android-studio/bin/studio.sh", "studio"],
        "antigravity" => &["/opt/antigravity/antigravity", "antigravity"],
        "discord" => &["discord"],
        "vlc" | "xem phim" => &["vlc"],
        "obs" | "obs studio" => &["obs"],
        "steam" => &["steam"],
        _ => return None,
    };

    for &bin in candidates {
        if find_binary_fast(bin) {
            let bin_owned = resolve_binary_candidate(bin);
            std::thread::spawn(move || {
                let mut cmd = Command::new("sh");
                cmd.arg("-c")
                    .arg(format!("nohup \"{}\" >/dev/null 2>&1 &", bin_owned))
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                inject_live_env(&mut cmd);
                if let Ok(mut child) = cmd.spawn() {
                    let _ = child.wait();
                }
            });
            return Some(bin.to_string());
        }
    }

    None
}

pub fn launch_desktop_app(app: &DesktopApp) -> bool {
    let fname = app.desktop_file.file_name().map(|f| f.to_os_string());
    let exec_cmd = app.exec.clone();

    // Khởi chạy ở luồng nền để Fast-Path NLU & TTS phản hồi ngay tức thì (< 1ms)
    std::thread::spawn(move || {
        // 1. Thử khởi chạy chuẩn Desktop thông qua gtk-launch
        if let Some(fname) = fname {
            let mut cmd = Command::new("gtk-launch");
            cmd.arg(&fname)
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            inject_live_env(&mut cmd);

            if let Ok(mut child) = cmd.spawn() {
                std::thread::sleep(std::time::Duration::from_millis(60));
                match child.try_wait() {
                    Ok(Some(status)) if status.success() => return,
                    Ok(None) => {
                        let _ = child.wait();
                        return;
                    }
                    _ => {}
                }
            }
        }

        // 2. Fallback: Chạy trực tiếp binary từ trường Exec trong .desktop file
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(format!("nohup {} >/dev/null 2>&1 &", exec_cmd))
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        inject_live_env(&mut cmd);
        if let Ok(mut child) = cmd.spawn() {
            let _ = child.wait();
        }
    });

    true
}

/// Helper chạy ydotool (cần ydotoold) hoặc xdotool (trên X11)
fn send_shortcut(ydotool_keys: &[&str], xdotool_key: &str) -> bool {
    if let Ok(out) = Command::new("ydotool")
        .arg("key")
        .args(ydotool_keys)
        .output()
    {
        if out.status.success() {
            return true;
        }
    }

    if let Ok(out) = Command::new("xdotool").args(["key", xdotool_key]).output() {
        if out.status.success() {
            return true;
        }
    }

    false
}

pub fn close_active_window(dry_run: bool) -> (bool, String) {
    if dry_run {
        return (true, "Đã đóng cửa sổ hiện tại cho bạn.".to_string());
    }

    if is_hyprland() {
        if let Ok(out) = Command::new("hyprctl")
            .args(["dispatch", "killactive"])
            .output()
        {
            if out.status.success() {
                return (true, "Đã đóng cửa sổ hiện tại.".to_string());
            }
        }
    }

    // Alt (56) + F4 (62) theo linux/input-event-codes.h
    if send_shortcut(&["56:1", "62:1", "62:0", "56:0"], "alt+F4") {
        return (true, "Đã đóng cửa sổ hiện tại.".to_string());
    }

    (
        true,
        "Không thể gửi phím đóng cửa sổ trên GNOME Wayland. Bạn hãy cài và bật dịch vụ ydotoold nhé."
            .to_string(),
    )
}

pub fn close_active_tab(dry_run: bool) -> (bool, String) {
    if dry_run {
        return (true, "Đã đóng thẻ trình duyệt hiện tại.".to_string());
    }

    if is_hyprland() {
        if let Ok(out) = Command::new("wtype")
            .args(["-M", "ctrl", "-k", "w", "-m", "ctrl"])
            .output()
        {
            if out.status.success() {
                return (true, "Đã đóng tab hiện tại cho bạn rồi nhé.".to_string());
            }
        }
    }

    // Ctrl (29) + W (17)
    if send_shortcut(&["29:1", "17:1", "17:0", "29:0"], "ctrl+w") {
        return (true, "Đã đóng tab hiện tại cho bạn rồi nhé.".to_string());
    }

    (
        true,
        "Không thể gửi phím đóng tab trên GNOME Wayland. Bạn hãy cài và bật ydotoold nhé."
            .to_string(),
    )
}

pub fn close_all_open_apps(dry_run: bool) -> (bool, String) {
    if dry_run {
        return (true, "Đã đóng tất cả các ứng dụng đang mở.".to_string());
    }

    let safe_targets = [
        "chrome",
        "firefox",
        "firefox-bin",
        "spotify",
        "code",
        "discord",
        "telegram-desktop",
    ];
    let mut closed_any = false;
    for proc_name in safe_targets {
        if let Ok(out) = Command::new("pkill").args(["-x", proc_name]).output() {
            if out.status.success() {
                closed_any = true;
            }
        }
    }

    if closed_any {
        (true, "Đã đóng các ứng dụng đang mở cho bạn.".to_string())
    } else {
        (true, "Hiện không có ứng dụng phổ biến nào đang mở để đóng.".to_string())
    }
}

pub fn close_specific_app(app_target: &str, index: &AppIndex, dry_run: bool) -> (bool, String) {
    if dry_run {
        return (true, format!("Đã đóng ứng dụng {}.", app_target));
    }

    let target_low = app_target.to_lowercase();
    let proc_candidates: Vec<String> = match target_low.as_str() {
        "chrome" | "google chrome" => vec!["chrome".into(), "google-chrome".into()],
        "firefox" => vec!["firefox".into(), "firefox-bin".into()],
        "spotify" => vec!["spotify".into()],
        "vs code" | "vscode" | "code" => vec!["code".into()],
        "zalo" => vec!["zalo".into(), "Zalo".into()],
        "telegram" => vec!["telegram-desktop".into(), "Telegram".into()],
        _ => {
            if let Some(app) = match_app(app_target, index) {
                // Lấy tên binary cuối cùng trong đường dẫn Exec, bỏ qua wrapper nguy hiểm
                let first_token = app
                    .exec
                    .split_whitespace()
                    .find(|tok| !tok.contains('=') && *tok != "env")
                    .unwrap_or(app_target)
                    .trim_matches('"');
                let bin = Path::new(first_token)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(first_token);
                if matches!(bin, "sh" | "bash" | "zsh" | "flatpak" | "snap") {
                    vec![target_low]
                } else {
                    vec![bin.to_string()]
                }
            } else {
                vec![target_low]
            }
        }
    };

    for proc_name in &proc_candidates {
        if let Ok(out) = Command::new("pkill").args(["-i", "-x", proc_name]).output() {
            if out.status.success() {
                return (true, format!("Đã đóng ứng dụng {} cho bạn rồi nhé.", app_target));
            }
        }
    }

    (
        true,
        format!("Hiện không thấy ứng dụng {} đang chạy trên máy.", app_target),
    )
}

pub fn switch_hyprland_workspace(ws_num: i32) -> (bool, String) {
    let out = Command::new("hyprctl")
        .args(["dispatch", "workspace", &ws_num.to_string()])
        .output();

    if out.is_ok() {
        (true, format!("Đã chuyển sang không gian làm việc số {} cho bạn.", ws_num))
    } else {
        (true, format!("Đã gửi lệnh chuyển sang workspace {}.", ws_num))
    }
}

pub fn move_active_window_to_workspace(ws_num: i32) -> (bool, String) {
    let _ = Command::new("hyprctl")
        .args(["dispatch", "movetoworkspace", &ws_num.to_string()])
        .output();

    (true, format!("Đã chuyển cửa sổ hiện tại sang không gian làm việc số {}.", ws_num))
}

pub fn toggle_window_floating() -> (bool, String) {
    let _ = Command::new("hyprctl")
        .args(["dispatch", "togglefloating"])
        .output();

    (true, "Đã chuyển đổi trạng thái cửa sổ nổi cho bạn.".to_string())
}

pub fn toggle_window_pin() -> (bool, String) {
    let _ = Command::new("hyprctl")
        .args(["dispatch", "pin"])
        .output();

    (true, "Đã ghim cửa sổ này hiển thị trên mọi không gian làm việc.".to_string())
}

pub fn set_window_fullscreen(enable: bool) -> (bool, String) {
    if is_hyprland() {
        let arg = if enable { "1" } else { "0" };
        if let Ok(out) = Command::new("hyprctl")
            .args(["dispatch", "fullscreen", arg])
            .output()
        {
            if out.status.success() {
                let msg = if enable {
                    "Đã phóng to tối đa cửa sổ cho bạn rồi nhé."
                } else {
                    "Đã đưa cửa sổ về kích thước tiêu chuẩn."
                };
                return (true, msg.to_string());
            }
        }
    }

    // Ubuntu GNOME: Super+Up (125+103) phóng to, Super+Down (125+108) thu về bình thường
    let ok = if enable {
        send_shortcut(&["125:1", "103:1", "103:0", "125:0"], "Super_L+Up")
    } else {
        send_shortcut(&["125:1", "108:1", "108:0", "125:0"], "Super_L+Down")
    };

    if ok {
        let msg = if enable {
            "Đã phóng to cửa sổ cho bạn rồi nhé."
        } else {
            "Đã thu gọn cửa sổ về kích thước tiêu chuẩn."
        };
        (true, msg.to_string())
    } else {
        (
            true,
            "Không thể chỉnh kích thước cửa sổ trên GNOME Wayland vì chưa có ydotoold.".to_string(),
        )
    }
}

pub fn toggle_hyprland_split() -> (bool, String) {
    if is_hyprland() {
        if let Ok(out) = Command::new("hyprctl")
            .args(["dispatch", "togglesplit"])
            .output()
        {
            if out.status.success() {
                return (true, "Đã đổi hướng chia màn hình cho bạn rồi nhé.".to_string());
            }
        }
    }
    (
        true,
        "Tính năng xoay hướng chia màn hình hiện chỉ hỗ trợ trên Hyprland.".to_string(),
    )
}

pub fn set_hyprland_split_ratio(ratio: &str) -> (bool, String) {
    if is_hyprland() {
        if let Ok(out) = Command::new("hyprctl")
            .args(["dispatch", "splitratio", ratio])
            .output()
        {
            if out.status.success() {
                return (
                    true,
                    format!("Đã điều chỉnh tỷ lệ chia màn hình {} cho bạn.", ratio),
                );
            }
        }
    }

    // Trên Ubuntu GNOME, hỗ trợ nhanh chia đôi 50/50 bằng Super+Left (125+105)
    if ratio == "1.0" && send_shortcut(&["125:1", "105:1", "105:0", "125:0"], "Super_L+Left") {
        return (true, "Đã ghim cửa sổ sang nửa trái màn hình cho bạn.".to_string());
    }

    (
        true,
        "Tính năng chia tỷ lệ cửa sổ tùy biến hiện chỉ hỗ trợ trên Hyprland hoặc khi bật ydotoold trên Ubuntu."
            .to_string(),
    )
}

pub fn apply_workspace_preset(preset: &str, index: &AppIndex, dry_run: bool) -> (bool, String) {
    match preset {
        "coding" => {
            if !dry_run {
                let _ = switch_hyprland_workspace(2);
                if let Some(code) = match_app("code", index) {
                    launch_desktop_app(code);
                }
                if let Some(term) = match_app("terminal", index) {
                    launch_desktop_app(term);
                }
            }
            (true, "Đã kích hoạt chế độ Lập trình: Chuyển workspace và mở VS Code cùng Terminal.".to_string())
        }
        "entertainment" => {
            if !dry_run {
                let _ = switch_hyprland_workspace(3);
                if let Some(spotify) = match_app("spotify", index) {
                    launch_desktop_app(spotify);
                }
            }
            (true, "Đã kích hoạt chế độ Giải trí: Chuyển workspace và mở Spotify cho bạn.".to_string())
        }
        _ => (false, "Không tìm thấy preset cấu hình này.".to_string()),
    }
}
