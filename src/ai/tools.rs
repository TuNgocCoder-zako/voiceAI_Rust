use crate::ai::ollama::{ToolCall, ToolDefinition};
use crate::config::Config;
use crate::core::memory::MemoryManager;
use crate::core::nlu::router::TIMER_MANAGER;
use crate::speech::{
    adjust_voice_speed, list_available_voices_summary, set_voice_by_query, set_voice_speed,
};
use crate::tools::apps::{
    close_active_tab, close_active_window, close_specific_app, launch_desktop_app, match_app,
    try_launch_known_binary, AppIndex,
};
use crate::tools::dev::{check_docker_containers, check_java_version, get_git_status_summary};
use crate::tools::files::{
    cancel_pending_delete, confirm_pending_delete, create_home_file, edit_home_file,
    format_found_files_list, read_home_file, rename_home_file, request_delete_files,
    search_home_files, show_in_file_manager,
};
use crate::tools::system::{
    adjust_brightness, adjust_system_volume, format_system_volume_status, get_battery_info,
    get_clipboard_content, get_cpu_info, get_current_media_track, get_disk_info,
    get_network_speed_info, get_ram_info, get_system_hardware_info, get_system_volume_status,
    get_uptime_info, get_vietnamese_date, get_vietnamese_time, lock_screen, media_next,
    media_pause, media_play, media_previous, request_lock_and_sleep, set_asus_profile,
    set_bluetooth_state, set_system_mute, set_system_volume, set_wifi_state, take_screenshot,
};
use crate::tools::web::{
    get_weather_info, open_google_search, open_url, open_youtube_search, search_web_live,
};
use serde_json::{json, Value};
use std::sync::LazyLock;

static TOOL_CONFIG: LazyLock<Config> = LazyLock::new(Config::default);

fn core_desktop_tool_definitions() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition::function(
            "open_app_or_website",
            "Open a Linux desktop app, website shortcut, URL, or search YouTube/Google.",
            json!({
                "type": "object",
                "properties": {
                    "target": { "type": "string", "description": "App name, website, or URL." },
                    "search_youtube": { "type": "string", "description": "YouTube search query." },
                    "search_google": { "type": "string", "description": "Google search query." }
                }
            }),
        ),
        ToolDefinition::function(
            "close_app_or_window",
            "Close an app, current window, or active browser tab.",
            json!({
                "type": "object",
                "properties": {
                    "target": { "type": "string", "description": "App name, 'window', or 'tab'." }
                },
                "required": ["target"]
            }),
        ),
        ToolDefinition::function(
            "system_control",
            "Control audio volume, screen brightness, Wi-Fi, Bluetooth, media, lock screen, lock & sleep (suspend PC), screenshot, or ASUS power mode.",
            json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "volume_up", "volume_down", "volume_set", "volume_mute", "volume_unmute",
                            "brightness_up", "brightness_down",
                            "wifi_on", "wifi_off", "bluetooth_on", "bluetooth_off",
                            "media_play", "media_pause", "media_next", "media_prev",
                            "lock_screen", "lock_and_sleep", "screenshot_region", "screenshot_full",
                            "asus_turbo", "asus_quiet", "asus_balanced"
                        ]
                    },
                    "percent": { "type": "integer", "description": "Volume percent 0-100 for volume_set." }
                },
                "required": ["action"]
            }),
        ),
        ToolDefinition::function(
            "get_system_info",
            "Get current time, date, battery, CPU, RAM, disk, uptime, overall hardware config, network ping, volume, git status, docker ps, java, clipboard, or media track.",
            json!({
                "type": "object",
                "properties": {
                    "topic": {
                        "type": "string",
                        "enum": ["time", "date", "battery", "cpu", "ram", "disk", "uptime", "hardware", "network", "volume", "git", "docker", "java", "clipboard", "media"]
                    }
                },
                "required": ["topic"]
            }),
        ),
        ToolDefinition::function(
            "get_weather",
            "Get current weather for a city.",
            json!({
                "type": "object",
                "properties": {
                    "location": { "type": "string", "description": "City name." }
                },
                "required": ["location"]
            }),
        ),
        ToolDefinition::function(
            "search_web",
            "Search the web (DuckDuckGo + Vietnamese Wikipedia) for current facts, news, or general knowledge.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search query." }
                },
                "required": ["query"]
            }),
        ),
        ToolDefinition::function(
            "set_timer_or_alarm",
            "Create, check, or cancel a countdown timer or alarm. Always use mode='check' when the user asks how much time is left or whether an earlier alarm/timer is about to ring (never guess using current time).",
            json!({
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["timer", "alarm", "check", "cancel"] },
                    "minutes": { "type": "number" },
                    "hour": { "type": "integer" },
                    "minute": { "type": "integer" },
                    "label": { "type": "string" }
                },
                "required": ["mode"]
            }),
        ),
        ToolDefinition::function(
            "configure_voice",
            "Change TTS speaking voice (male/female/regional profiles like ngoc_lan, quang_huy, yen_nhi, minh_anh, thu_ha, thanh_nien) or adjust speaking speed (faster, slower, reset_speed, status).",
            json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["set_voice", "next_voice", "faster", "slower", "reset_speed", "status"]
                    },
                    "voice": {
                        "type": "string",
                        "description": "Voice name, gender, or region when action is 'set_voice' (e.g. 'nam', 'nu', 'ngoc lan', 'quang huy', 'yen nhi', 'mien nam', 'thanh nien')."
                    }
                },
                "required": ["action"]
            }),
        ),
        ToolDefinition::function(
            "manage_memory",
            "Save, read, or delete persistent personal notes and long-term user facts across sessions.",
            json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["add_note", "read_notes", "delete_note", "clear_notes", "remember_fact", "list_facts", "forget_fact"]
                    },
                    "content": {
                        "type": "string",
                        "description": "Note text, fact text, keyword, or 1-based index when deleting/adding."
                    }
                },
                "required": ["action"]
            }),
        ),
    ]
}

fn file_tool_definitions() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition::function(
            "search_home_files",
            "Search files in allowed home directories (Documents, Tài liệu, Downloads, Projects).",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Filename or extension keyword (e.g. 'CV PDF', 'bao cao')." },
                    "limit": { "type": "integer", "description": "Max results (default 8)." }
                },
                "required": ["query"]
            }),
        ),
        ToolDefinition::function(
            "read_home_file",
            "Read text/markdown/code content of a file inside allowed home directories.",
            json!({
                "type": "object",
                "properties": {
                    "target": { "type": "string", "description": "File path or filename." }
                },
                "required": ["target"]
            }),
        ),
        ToolDefinition::function(
            "manage_home_file",
            "Create, rename, or edit a file in allowed home folders (saves .bak backup before edits, blocks overwriting duplicate names).",
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["create", "rename", "append", "replace_text", "overwrite"] },
                    "target": { "type": "string", "description": "Target filename or path." },
                    "new_name": { "type": "string", "description": "New filename (no slash) when action=rename." },
                    "content": { "type": "string", "description": "Text content for create/append/replace_text/overwrite." },
                    "old_text": { "type": "string", "description": "Original substring when action=replace_text." }
                },
                "required": ["action", "target"]
            }),
        ),
        ToolDefinition::function(
            "delete_home_files",
            "Two-step safe file delete: call action=request first to list matching files; only call action=confirm after user approves in a later turn (opens checklist + sudo password prompt).",
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["request", "confirm", "cancel"] },
                    "targets": { "type": "array", "items": { "type": "string" }, "description": "Keywords or paths to stage for deletion." },
                    "indices": { "type": "array", "items": { "type": "integer" }, "description": "Optional 1-based item numbers approved by user." }
                },
                "required": ["action"]
            }),
        ),
    ]
}

pub fn assistant_tool_definitions() -> Vec<ToolDefinition> {
    let mut all = core_desktop_tool_definitions();
    all.extend(file_tool_definitions());
    all
}

/// Chọn lọc nhóm tool gọn nhất theo ngữ cảnh câu hỏi để tăng tốc độ suy luận và độ chính xác của mô hình nhỏ.
pub fn contextual_tool_definitions(prompt: &str, has_pending_delete: bool) -> Vec<ToolDefinition> {
    let low = prompt.to_lowercase();
    let is_file_ctx = has_pending_delete
        || [
            "file", "tệp", "tập tin", "thư mục", "folder", "tài liệu", "đổi tên",
            "home/", "~/", ".txt", ".md", ".pdf", ".doc", ".docx", ".php", ".sql",
            ".rs", ".json", ".yaml", ".toml", ".py", ".bak",
        ]
        .iter()
        .any(|&kw| low.contains(kw))
        || (["tìm ", "đọc ", "tạo ", "sửa ", "xóa ", "xoá ", "show ", "hiện ", "hiển thị "]
            .iter()
            .any(|&v| low.contains(v))
            && ["bản", "ghi chú", "cv", "báo cáo", "tài liệu", "demo", "home"]
                .iter()
                .any(|&k| low.contains(k)));

    if is_file_ctx {
        file_tool_definitions()
    } else {
        core_desktop_tool_definitions()
    }
}

fn parse_args_object(raw: &Value) -> Value {
    match raw {
        Value::Object(_) => raw.clone(),
        Value::String(s) => serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!({})),
        _ => json!({}),
    }
}

pub async fn execute_tool_call(call: &ToolCall, app_index: &AppIndex) -> String {
    let args = parse_args_object(&call.function.arguments);
    let name = call.function.name.as_str();

    match name {
        "open_app_or_website" => {
            if let Some(yt) = args.get("search_youtube").and_then(|v| v.as_str()) {
                let q = yt.trim();
                if !q.is_empty() {
                    return open_youtube_search(q);
                }
            }
            if let Some(gg) = args.get("search_google").and_then(|v| v.as_str()) {
                let q = gg.trim();
                if !q.is_empty() {
                    return open_google_search(q);
                }
            }
            let target = args
                .get("target")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if target.is_empty() {
                return "Thiếu tên ứng dụng hoặc trang web cần mở.".to_string();
            }

            let lower = target.to_lowercase();
            if let Some(app) = match_app(&lower, app_index) {
                launch_desktop_app(app);
                return format!("Đã mở ứng dụng {} thành công.", app.name);
            }
            if let Some(bin) = try_launch_known_binary(&lower) {
                return format!("Đã mở {} thành công.", bin);
            }
            if let Some(link) = TOOL_CONFIG.url_shortcuts.get(&lower) {
                open_url(link);
                let disp = TOOL_CONFIG
                    .url_display_names
                    .get(&lower)
                    .cloned()
                    .unwrap_or_else(|| target.to_string());
                return format!("Đã mở trang {} thành công.", disp);
            }
            if lower.starts_with("http://") || lower.starts_with("https://") || lower.contains('.') {
                let full_url = if lower.starts_with("http") {
                    target.to_string()
                } else {
                    format!("https://{}", target)
                };
                open_url(&full_url);
                return format!("Đã mở liên kết {} thành công.", full_url);
            }
            format!("Không tìm thấy ứng dụng hoặc lối tắt phù hợp cho '{}'.", target)
        }

        "close_app_or_window" => {
            let target = args
                .get("target")
                .and_then(|v| v.as_str())
                .unwrap_or("window")
                .trim();
            match target.to_lowercase().as_str() {
                "window" | "cửa sổ" | "active" => close_active_window(false).1,
                "tab" => close_active_tab(false).1,
                other => close_specific_app(other, app_index, false).1,
            }
        }

        "system_control" => {
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            match action {
                "volume_up" => {
                    if adjust_system_volume("10%+") {
                        get_system_volume_status()
                            .map(|(cur, _)| format!("Đã tăng âm lượng lên mức {}%.", cur))
                            .unwrap_or_else(|| "Đã tăng âm lượng lên 10%.".to_string())
                    } else {
                        "Không thể tăng âm lượng hệ thống lúc này.".to_string()
                    }
                }
                "volume_down" => {
                    if adjust_system_volume("10%-") {
                        get_system_volume_status()
                            .map(|(cur, _)| format!("Đã giảm âm lượng xuống mức {}%.", cur))
                            .unwrap_or_else(|| "Đã giảm âm lượng xuống 10%.".to_string())
                    } else {
                        "Không thể giảm âm lượng hệ thống lúc này.".to_string()
                    }
                }
                "volume_set" => {
                    let pct = args
                        .get("percent")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(50)
                        .min(100) as u32;
                    if set_system_volume(pct) {
                        format!("Đã đặt âm lượng ở mức {}%.", pct)
                    } else {
                        "Không thể đặt âm lượng hệ thống lúc này.".to_string()
                    }
                }
                "volume_mute" => {
                    if set_system_mute(true) {
                        "Đã tắt tiếng hệ thống.".to_string()
                    } else {
                        "Không thể tắt tiếng hệ thống lúc này.".to_string()
                    }
                }
                "volume_unmute" => {
                    if set_system_mute(false) {
                        "Đã bật lại âm thanh hệ thống.".to_string()
                    } else {
                        "Không thể bật lại âm thanh hệ thống lúc này.".to_string()
                    }
                }
                "brightness_up" => {
                    if adjust_brightness("+10%") {
                        "Đã tăng độ sáng màn hình.".to_string()
                    } else {
                        "Không điều chỉnh được độ sáng trên màn hình này.".to_string()
                    }
                }
                "brightness_down" => {
                    if adjust_brightness("10%-") {
                        "Đã giảm độ sáng màn hình.".to_string()
                    } else {
                        "Không điều chỉnh được độ sáng trên màn hình này.".to_string()
                    }
                }
                "wifi_on" => {
                    set_wifi_state(true);
                    "Đã bật Wi-Fi.".to_string()
                }
                "wifi_off" => {
                    set_wifi_state(false);
                    "Đã tắt Wi-Fi.".to_string()
                }
                "bluetooth_on" => {
                    set_bluetooth_state(true);
                    "Đã bật Bluetooth.".to_string()
                }
                "bluetooth_off" => {
                    set_bluetooth_state(false);
                    "Đã tắt Bluetooth.".to_string()
                }
                "media_play" => {
                    media_play();
                    "Đã tiếp tục phát nhạc.".to_string()
                }
                "media_pause" => {
                    media_pause();
                    "Đã tạm dừng nhạc.".to_string()
                }
                "media_next" => {
                    media_next();
                    "Đã chuyển sang bài tiếp theo.".to_string()
                }
                "media_prev" => {
                    media_previous();
                    "Đã quay lại bài trước.".to_string()
                }
                "lock_screen" => {
                    lock_screen();
                    "Đã khóa màn hình.".to_string()
                }
                "lock_and_sleep" => {
                    request_lock_and_sleep();
                    "Đã lên lịch khóa màn hình và đưa máy về chế độ ngủ ngay sau khi trả lời xong.".to_string()
                }
                "screenshot_region" => take_screenshot("region"),
                "screenshot_full" => take_screenshot("full"),
                "asus_turbo" => set_asus_profile("Performance"),
                "asus_quiet" => set_asus_profile("Quiet"),
                "asus_balanced" => set_asus_profile("Balanced"),
                other => format!("Không hỗ trợ hành động '{}'.", other),
            }
        }

        "get_system_info" => {
            let topic = args
                .get("topic")
                .and_then(|v| v.as_str())
                .unwrap_or("hardware")
                .to_string();
            tokio::task::spawn_blocking(move || match topic.as_str() {
                "time" => get_vietnamese_time(),
                "date" => get_vietnamese_date(),
                "battery" => get_battery_info(),
                "cpu" => get_cpu_info(),
                "ram" => get_ram_info(),
                "disk" => get_disk_info(),
                "uptime" => get_uptime_info(),
                "hardware" => get_system_hardware_info(),
                "network" => get_network_speed_info(),
                "volume" => format_system_volume_status(),
                "git" => get_git_status_summary(),
                "docker" => check_docker_containers(),
                "java" => check_java_version(),
                "clipboard" => get_clipboard_content(),
                "media" => get_current_media_track(),
                other => format!("Không rõ mục thông tin '{}'.", other),
            })
            .await
            .unwrap_or_else(|_| "Lỗi đọc thông tin hệ thống.".to_string())
        }

        "get_weather" => {
            let loc = args
                .get("location")
                .and_then(|v| v.as_str())
                .unwrap_or("Hanoi")
                .to_string();
            tokio::task::spawn_blocking(move || get_weather_info(&loc))
                .await
                .unwrap_or_else(|_| "Không lấy được thông tin thời tiết.".to_string())
        }

        "search_web" => {
            let q = args
                .get("query")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            search_web_live(q).await
        }

        "set_timer_or_alarm" => {
            let mode = args.get("mode").and_then(|v| v.as_str()).unwrap_or("check");
            let label = args.get("label").and_then(|v| v.as_str()).unwrap_or("");
            match mode {
                "timer" => {
                    let mins = args.get("minutes").and_then(|v| v.as_f64()).unwrap_or(5.0);
                    TIMER_MANAGER.add_timer(mins, label)
                }
                "alarm" => {
                    let hr = args.get("hour").and_then(|v| v.as_u64()).unwrap_or(7) as u32;
                    let mn = args.get("minute").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                    if hr > 23 || mn > 59 {
                        "Giờ báo thức không hợp lệ.".to_string()
                    } else {
                        TIMER_MANAGER.add_alarm(hr, mn, label)
                    }
                }
                "cancel" => TIMER_MANAGER.cancel_all(),
                _ => TIMER_MANAGER.check_timers(),
            }
        }

        "configure_voice" => {
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("status");
            match action {
                "set_voice" => {
                    let voice = args.get("voice").and_then(|v| v.as_str()).unwrap_or("");
                    set_voice_by_query(voice).unwrap_or_else(|e| e)
                }
                "next_voice" => set_voice_by_query("khác").unwrap_or_else(|e| e),
                "faster" => adjust_voice_speed(0.15),
                "slower" => adjust_voice_speed(-0.15),
                "reset_speed" => set_voice_speed(1.15),
                _ => list_available_voices_summary(),
            }
        }

        "search_home_files" => {
            let query = args
                .get("query")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(5).min(10) as usize;
            tokio::task::spawn_blocking(move || {
                let hits = search_home_files(&query, limit);
                if hits.is_empty() {
                    format!(
                        "Không tìm thấy tệp nào khớp với '{}' trong các thư mục làm việc thuộc Home.",
                        query
                    )
                } else {
                    let paths: Vec<std::path::PathBuf> = hits.iter().map(|h| h.path.clone()).collect();
                    show_in_file_manager(&paths);
                    format!(
                        "Tìm thấy {} mục phù hợp (đã mở ứng dụng Thư mục hiển thị):\n{}",
                        hits.len(),
                        format_found_files_list(&hits)
                    )
                }
            })
            .await
            .unwrap_or_else(|_| "Lỗi khi tìm kiếm tệp.".to_string())
        }

        "read_home_file" => {
            let target = args
                .get("target")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            tokio::task::spawn_blocking(move || read_home_file(&target))
                .await
                .unwrap_or_else(|_| "Lỗi khi đọc tệp.".to_string())
        }

        "manage_home_file" => {
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let target = args
                .get("target")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let new_name = args
                .get("new_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let content = args
                .get("content")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let old_text = args
                .get("old_text")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());

            tokio::task::spawn_blocking(move || match action.as_str() {
                "create" => create_home_file(&target, &content),
                "rename" => rename_home_file(&target, &new_name),
                "append" | "replace_text" | "replace" | "overwrite" => {
                    edit_home_file(&target, &action, &content, old_text.as_deref())
                }
                other => format!("Hành động '{}' không được hỗ trợ.", other),
            })
            .await
            .unwrap_or_else(|_| "Lỗi khi thao tác tệp.".to_string())
        }

        "delete_home_files" => {
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("request")
                .to_string();
            let mut targets: Vec<String> = args
                .get("targets")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            if targets.is_empty() {
                if let Some(single) = args.get("target").and_then(|v| v.as_str()) {
                    targets.push(single.to_string());
                }
            }
            let indices: Option<Vec<usize>> = args.get("indices").and_then(|v| v.as_array()).map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_u64().map(|n| n as usize))
                    .collect()
            });

            tokio::task::spawn_blocking(move || match action.as_str() {
                "request" => request_delete_files(&targets),
                "confirm" => confirm_pending_delete(indices.as_deref()),
                "cancel" => cancel_pending_delete(),
                other => format!("Hành động xóa '{}' không hợp lệ.", other),
            })
            .await
            .unwrap_or_else(|_| "Lỗi khi xử lý xóa tệp.".to_string())
        }

        "manage_memory" => {
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("read_notes");
            let content = args
                .get("content")
                .or_else(|| args.get("text"))
                .or_else(|| args.get("target"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let mem = MemoryManager::global();
            match action {
                "add_note" => mem.add_note(content),
                "read_notes" => mem.read_notes(),
                "delete_note" => mem.remove_note(content),
                "clear_notes" => mem.clear_notes(),
                "remember_fact" => mem.add_fact(content),
                "list_facts" => mem.list_facts(),
                "forget_fact" => mem.forget_fact(content),
                other => format!("Hành động bộ nhớ '{}' không được hỗ trợ.", other),
            }
        }

        other => format!("Tool '{}' chưa được hỗ trợ.", other),
    }
}
