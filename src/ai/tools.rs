use crate::ai::ollama::{ToolCall, ToolDefinition};
use crate::config::Config;
use crate::core::nlu::router::TIMER_MANAGER;
use crate::tools::apps::{
    close_active_tab, close_active_window, close_specific_app, launch_desktop_app, match_app,
    try_launch_known_binary, AppIndex,
};
use crate::tools::dev::{check_docker_containers, check_java_version, get_git_status_summary};
use crate::tools::system::{
    adjust_brightness, adjust_system_volume, get_battery_info, get_clipboard_content, get_cpu_info,
    get_current_media_track, get_network_speed_info, get_system_hardware_info, get_vietnamese_date,
    get_vietnamese_time, lock_screen, media_next, media_pause, media_play, media_previous,
    set_asus_profile, set_bluetooth_state, set_system_volume, set_wifi_state, take_screenshot,
    toggle_system_mute,
};
use crate::tools::web::{
    get_weather_info, open_google_search, open_url, open_youtube_search, search_web_live,
};
use serde_json::{json, Value};
use std::sync::LazyLock;

static TOOL_CONFIG: LazyLock<Config> = LazyLock::new(Config::default);

pub fn assistant_tool_definitions() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition::function(
            "open_app_or_website",
            "Mở một ứng dụng trên Linux (Firefox, Chrome, VS Code, Spotify, Terminal, DBeaver, ONLYOFFICE, Cài đặt, Tệp, Trình duyệt...) hoặc trang web (YouTube, GitHub, Facebook, Gmail, Zalo, TikTok, ChatGPT...) hoặc tìm kiếm trên YouTube/Google.",
            json!({
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "description": "Tên ứng dụng, trang web (vd: 'Spotify', 'trình duyệt', 'GitHub'), hoặc URL."
                    },
                    "search_youtube": {
                        "type": "string",
                        "description": "Từ khóa cần tìm/phát trên YouTube (nếu người dùng muốn mở bài hát/video trên YouTube)."
                    },
                    "search_google": {
                        "type": "string",
                        "description": "Từ khóa cần mở tab tìm kiếm trên Google."
                    }
                }
            }),
        ),
        ToolDefinition::function(
            "close_app_or_window",
            "Đóng ứng dụng đang mở, đóng tab hoặc đóng cửa sổ hiện tại.",
            json!({
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "description": "Tên ứng dụng cần đóng, hoặc 'window' cho cửa sổ hiện tại, 'tab' cho tab hiện tại."
                    }
                },
                "required": ["target"]
            }),
        ),
        ToolDefinition::function(
            "system_control",
            "Điều khiển phần cứng, âm thanh, độ sáng, mạng, media hoặc khóa màn hình/chụp ảnh màn hình.",
            json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "volume_up", "volume_down", "volume_set", "volume_mute",
                            "brightness_up", "brightness_down",
                            "wifi_on", "wifi_off", "bluetooth_on", "bluetooth_off",
                            "media_play", "media_pause", "media_next", "media_prev",
                            "lock_screen", "screenshot_region", "screenshot_full",
                            "asus_turbo", "asus_quiet", "asus_balanced"
                        ],
                        "description": "Hành động điều khiển hệ thống cần thực thi."
                    },
                    "percent": {
                        "type": "integer",
                        "description": "Mức phần trăm (0-100) dùng khi action là volume_set."
                    }
                },
                "required": ["action"]
            }),
        ),
        ToolDefinition::function(
            "get_system_info",
            "Kiểm tra giờ hiện tại, ngày tháng, pin, CPU, RAM/cấu hình máy, tốc độ mạng, Git status, Docker container, Java, clipboard hoặc bài hát đang phát.",
            json!({
                "type": "object",
                "properties": {
                    "topic": {
                        "type": "string",
                        "enum": ["time", "date", "battery", "cpu", "hardware", "network", "git", "docker", "java", "clipboard", "media"],
                        "description": "Thông tin cần tra cứu trên máy."
                    }
                },
                "required": ["topic"]
            }),
        ),
        ToolDefinition::function(
            "get_weather",
            "Lấy thông tin thời tiết hiện tại theo thành phố hoặc khu vực.",
            json!({
                "type": "object",
                "properties": {
                    "location": {
                        "type": "string",
                        "description": "Tên thành phố (vd: 'Hanoi', 'Ho Chi Minh', 'Da Nang')."
                    }
                },
                "required": ["location"]
            }),
        ),
        ToolDefinition::function(
            "search_web",
            "Tìm kiếm thông tin thực tế mới nhất trên Internet (DuckDuckGo + Wikipedia tiếng Việt) cho câu hỏi thời sự, kiến thức chưa chắc chắn, giá cả, tin tức, con người, sự kiện.",
            json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Câu truy vấn tìm kiếm rõ ràng."
                    }
                },
                "required": ["query"]
            }),
        ),
        ToolDefinition::function(
            "set_timer_or_alarm",
            "Đặt hẹn giờ đếm ngược, đặt báo thức, kiểm tra hoặc hủy hẹn giờ.",
            json!({
                "type": "object",
                "properties": {
                    "mode": {
                        "type": "string",
                        "enum": ["timer", "alarm", "check", "cancel"],
                        "description": "timer = đếm ngược (minutes), alarm = báo thức giờ:phút, check = xem, cancel = hủy tất cả."
                    },
                    "minutes": {
                        "type": "number",
                        "description": "Số phút đếm ngược (cho mode='timer')."
                    },
                    "hour": {
                        "type": "integer",
                        "description": "Giờ báo thức 0-23 (cho mode='alarm')."
                    },
                    "minute": {
                        "type": "integer",
                        "description": "Phút báo thức 0-59 (cho mode='alarm')."
                    },
                    "label": {
                        "type": "string",
                        "description": "Nhãn nhắc nhở tùy chọn."
                    }
                },
                "required": ["mode"]
            }),
        ),
    ]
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
                    adjust_system_volume("+10%");
                    "Đã tăng âm lượng lên 10%.".to_string()
                }
                "volume_down" => {
                    adjust_system_volume("-10%");
                    "Đã giảm âm lượng xuống 10%.".to_string()
                }
                "volume_set" => {
                    let pct = args
                        .get("percent")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(50)
                        .min(100) as u32;
                    set_system_volume(pct);
                    format!("Đã đặt âm lượng ở mức {}%.", pct)
                }
                "volume_mute" => {
                    toggle_system_mute();
                    "Đã bật/tắt tiếng hệ thống.".to_string()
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
                "hardware" => get_system_hardware_info(),
                "network" => get_network_speed_info(),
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

        other => format!("Tool '{}' chưa được hỗ trợ.", other),
    }
}
