use crate::audio::{
    owner_profile_status_summary, request_voice_enrollment, reset_saved_owner_profile,
};
use crate::config::Config;
use crate::core::memory::MemoryManager;
use crate::core::state::{request_open_settings, set_global_theme_mode, ThemeMode};
use crate::core::nlu::fuzzy::fuzzy_match_canonical_action;
use crate::core::nlu::normalize::{clean_user_input, MULTI_SPACE_RE};
use crate::core::nlu::patterns::*;
use crate::speech::{
    adjust_voice_speed, list_available_voices_summary, set_voice_by_query, set_voice_speed,
};
use crate::tools::apps::*;
use crate::tools::dev::*;
use crate::tools::files::{
    cancel_pending_delete, confirm_pending_delete, handle_fast_file_command, has_pending_delete,
};
use crate::tools::system::*;
use crate::tools::timer::TimerManager;
use crate::tools::web::*;
use regex::Regex;
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;

pub static TIMER_MANAGER: LazyLock<TimerManager> = LazyLock::new(TimerManager::new);
static GLOBAL_CONFIG: LazyLock<Config> = LazyLock::new(Config::default);

static SIMPLE_MATH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:tính|bao nhiêu là)?\s*(\d+(?:\.\d+)?)\s*([\+\-\*\/x×÷]|cộng|trừ|nhân|chia)\s*(\d+(?:\.\d+)?)\s*(?:bằng bao nhiêu|\?)?$").unwrap()
});

pub fn fast_path_nlu(
    user_text: &str,
    app_index: &AppIndex,
    dry_run: bool,
) -> (bool, String) {
    let low = user_text.trim().to_lowercase();
    let skip_compound = low.starts_with("ghi chú ")
        || low.starts_with("nhớ ")
        || low.starts_with("hãy nhớ ")
        || low.starts_with("ghi nhớ ")
        || low.starts_with("tìm ");
    if !skip_compound {
        // Ưu tiên tách lệnh ghép nhiều vế hợp lệ (vd: "tắt wifi rồi giảm âm lượng", "bật bluetooth và mở youtube")
        if let Some((compound_ok, compound_rep)) =
            try_compound_fast_path(user_text, app_index, dry_run)
        {
            if compound_ok {
                return (true, compound_rep);
            }
        }
    }

    let (ok, rep) = fast_path_nlu_internal(user_text, app_index, dry_run, false, true);
    if ok {
        return (true, rep);
    }

    (false, String::new())
}

fn split_compound_clauses(text: &str) -> Option<Vec<String>> {
    let low = text.to_lowercase();
    let seps = [" sau đó rồi ", " sau đó ", " rồi ", "; ", ", ", " và "];
    let matched_sep = seps.iter().find(|&&s| low.contains(s))?;

    let mut clauses = Vec::new();
    let mut remaining = text.trim();
    while !remaining.is_empty() {
        let rem_low = remaining.to_lowercase();
        if let Some(pos) = rem_low.find(matched_sep) {
            let head = remaining[..pos].trim();
            if !head.is_empty() {
                clauses.push(head.to_string());
            }
            remaining = remaining[pos + matched_sep.len()..].trim();
        } else {
            clauses.push(remaining.to_string());
            break;
        }
        if clauses.len() >= 3 {
            if !remaining.is_empty() {
                return None;
            }
            break;
        }
    }

    if clauses.len() >= 2 && clauses.len() <= 3 {
        Some(clauses)
    } else {
        None
    }
}

fn try_compound_fast_path(
    user_text: &str,
    app_index: &AppIndex,
    dry_run: bool,
) -> Option<(bool, String)> {
    let clauses = split_compound_clauses(user_text)?;
    // Giai đoạn 1: Kiểm chứng tất cả vế đều là hành động Fast-Path thực thụ (không phải fallback hỏi lại)
    for clause in &clauses {
        let low = clause.to_lowercase();
        if low.len() < 4 || BARGE_IN_RE.is_match(low.trim()) {
            return None;
        }
        let (ok, _) = fast_path_nlu_internal(clause, app_index, true, false, false);
        if !ok {
            return None;
        }
    }

    // Giai đoạn 2: Thực thi tuần tự các vế và ghép câu phản hồi gọn gàng
    let mut replies = Vec::with_capacity(clauses.len());
    for clause in &clauses {
        let (ok, rep) = fast_path_nlu_internal(clause, app_index, dry_run, false, false);
        if !ok {
            return None;
        }
        let clean = rep.trim().trim_end_matches(['.', '!', '?']).trim();
        if !clean.is_empty() && !replies.iter().any(|r: &String| r == clean) {
            replies.push(clean.to_string());
        }
    }
    let joined = if replies.is_empty() {
        "Đã thực hiện xong.".to_string()
    } else {
        format!("{}.", replies.join(". "))
    };
    Some((true, joined))
}

fn fast_path_nlu_internal(
    user_text: &str,
    app_index: &AppIndex,
    dry_run: bool,
    is_retry: bool,
    allow_clarify_fallback: bool,
) -> (bool, String) {
    if user_text.trim().is_empty() {
        return (false, String::new());
    }

    let cleaned = clean_user_input(user_text);
    let norm_text: String = cleaned.nfkc().collect();
    let mut t = norm_text.to_lowercase().trim().trim_end_matches(['.', '!', '?']).to_string();
    t = MULTI_SPACE_RE.replace_all(&t, " ").to_string();

    // 0. Barge-in / Stop
    if BARGE_IN_RE.is_match(&t) {
        if !dry_run {
            media_pause();
        }
        return (true, String::new());
    }

    // 0.5. Identity & Greetings
    if IDENTITY_RE.is_match(&t) {
        return (
            true,
            "Tôi là Alexa, trợ lý ảo giọng nói tiếng Việt tối ưu bằng Rust. Tôi có thể giúp bạn mở ứng dụng, nghe nhạc, điều khiển máy tính, lập trình và giải đáp mọi thắc mắc.".to_string(),
        );
    }
    if GREETING_RE.is_match(&t) {
        return (
            true,
            "Chào bạn! Tôi có thể giúp gì cho bạn hôm nay?".to_string(),
        );
    }
    if HOW_ARE_YOU_RE.is_match(&t) {
        return (
            true,
            "Tôi luôn khỏe và sẵn sàng hỗ trợ bạn bất cứ lúc nào!".to_string(),
        );
    }

    // 0.6. Duyệt hoặc hủy danh sách xóa tệp đang chờ (ưu tiên tối đa)
    if !dry_run && has_pending_delete() {
        let is_confirm = !t.chars().any(|c| c.is_ascii_digit())
            && [
                "duyệt xóa",
                "xác nhận xóa",
                "đồng ý xóa",
                "ok xóa",
                "ok xóa đi",
                "xóa đi",
                "duyệt",
                "xác nhận",
                "đồng ý",
            ]
            .iter()
            .any(|&p| t == p || t.starts_with(&format!("{} ", p)));
        if is_confirm {
            return (true, confirm_pending_delete(None));
        }

        let is_cancel = [
            "hủy xóa",
            "hủy bỏ xóa",
            "không xóa",
            "không xóa nữa",
            "đừng xóa",
            "thôi không xóa",
            "hủy danh sách xóa",
        ]
        .iter()
        .any(|&p| t == p || t.starts_with(&format!("{} ", p)));
        if is_cancel {
            return (true, cancel_pending_delete());
        }
    }

    // 0.64. Hồ sơ giọng nói chủ nhân (đăng ký 5 lần Alexa / xóa / kiểm tra trạng thái)
    if let Some(reply) = handle_owner_voice_command(&t, dry_run) {
        return (true, reply);
    }

    // 0.65. Xử lý xác định lệnh Tìm/Hiển thị/Đổi tên/Yêu cầu Xóa tệp & thư mục trong Home (< 50ms)
    if let Some(reply) = handle_fast_file_command(&t, dry_run) {
        return (true, reply);
    }

    // 0.68. Xử lý đổi giọng đọc (Nam/Nữ/Vùng miền) và tăng/giảm tốc độ đọc (< 1ms, không qua LLM)
    if let Some(reply) = handle_fast_voice_command(&t, dry_run) {
        return (true, reply);
    }

    // 0.7. Chặn regex Fast-Path cướp nhầm các câu lệnh tệp phức tạp còn lại (để về Deep-Path LLM tool calling)
    if is_file_operation_intent(&t) {
        return (false, String::new());
    }

    // 1. Time & Date
    if TIME_RE.is_match(&t) {
        return (true, get_vietnamese_time());
    }
    if DATE_RE.is_match(&t) {
        return (true, get_vietnamese_date());
    }

    // 2. Battery
    if BATTERY_RE.is_match(&t) {
        if dry_run {
            return (true, "Pin hiện tại còn 85%.".to_string());
        }
        return (true, get_battery_info());
    }

    // 2.5. Git & Clipboard
    if GIT_STATUS_RE.is_match(&t) {
        if dry_run {
            return (true, "Trạng thái Git: Nhánh main sạch sẽ.".to_string());
        }
        return (true, get_git_status_summary());
    }
    if CLIPBOARD_RE.is_match(&t) {
        if dry_run {
            return (true, "Nội dung trong bộ nhớ tạm.".to_string());
        }
        return (true, get_clipboard_content());
    }

    // 2.6. Network speed
    if NETWORK_SPEED_RE.is_match(&t) {
        if dry_run {
            return (true, "Tốc độ mạng hiện tại: Độ trễ ping 35 ms, tải xuống 120 Mbps.".to_string());
        }
        return (true, get_network_speed_info());
    }

    // 3. Volume
    if VOLUME_MAX_RE.is_match(&t) {
        if !dry_run {
            let _ = set_system_volume(100);
        }
        return (true, "Đã đặt âm lượng ở mức tối đa 100 phần trăm.".to_string());
    }
    if VOLUME_MIN_RE.is_match(&t) {
        if !dry_run {
            let _ = set_system_volume(0);
        }
        return (true, "Đã đặt âm lượng ở mức tối thiểu 0 phần trăm.".to_string());
    }
    if VOLUME_INFO_RE.is_match(&t) {
        if dry_run {
            return (true, "Âm lượng hiện tại đang ở mức 70 phần trăm.".to_string());
        }
        return (true, format_system_volume_status());
    }
    if let Some(caps) = VOLUME_PCT_RE.captures(&t) {
        if let Some(m) = caps.get(1) {
            if let Ok(pct) = m.as_str().parse::<u32>() {
                let clamped = pct.min(100);
                let has_abs_prep = t.contains("lên")
                    || t.contains("xuống")
                    || t.contains("mức")
                    || t.contains("về")
                    || t.contains("tới")
                    || t.contains("đến");
                let is_relative_up = t.contains("tăng") && !has_abs_prep;
                let is_relative_down = t.contains("giảm") && !has_abs_prep;

                if is_relative_up {
                    if !dry_run {
                        if !adjust_system_volume(&format!("{}%+", clamped)) {
                            return (true, "Không thể điều chỉnh âm lượng hệ thống lúc này.".to_string());
                        }
                        if let Some((cur, _)) = get_system_volume_status() {
                            return (
                                true,
                                format!("Đã tăng âm lượng thêm {} phần trăm, hiện tại ở mức {} phần trăm.", clamped, cur),
                            );
                        }
                    }
                    return (true, format!("Đã tăng âm lượng thêm {} phần trăm.", clamped));
                } else if is_relative_down {
                    if !dry_run {
                        if !adjust_system_volume(&format!("{}%-", clamped)) {
                            return (true, "Không thể điều chỉnh âm lượng hệ thống lúc này.".to_string());
                        }
                        if let Some((cur, _)) = get_system_volume_status() {
                            return (
                                true,
                                format!("Đã giảm âm lượng đi {} phần trăm, hiện tại ở mức {} phần trăm.", clamped, cur),
                            );
                        }
                    }
                    return (true, format!("Đã giảm âm lượng đi {} phần trăm.", clamped));
                } else {
                    if !dry_run && !set_system_volume(clamped) {
                        return (true, "Không thể đặt âm lượng hệ thống lúc này.".to_string());
                    }
                    return (true, format!("Đã đặt âm lượng ở mức {} phần trăm.", clamped));
                }
            }
        }
    }
    if VOLUME_UNMUTE_RE.is_match(&t) {
        if !dry_run {
            let _ = set_system_mute(false);
        }
        return (true, "Đã bật lại âm thanh cho bạn.".to_string());
    }
    if VOLUME_MUTE_RE.is_match(&t) {
        if !dry_run {
            let _ = set_system_mute(true);
        }
        return (true, "Đã tắt tiếng hệ thống.".to_string());
    }
    if !t.contains("cửa sổ") && !t.contains("màn hình") && VOLUME_UP_RE.is_match(&t) {
        if !dry_run {
            if !adjust_system_volume("10%+") {
                return (true, "Không thể tăng âm lượng hệ thống lúc này.".to_string());
            }
            if let Some((cur, _)) = get_system_volume_status() {
                return (true, format!("Đã tăng âm lượng lên mức {} phần trăm.", cur));
            }
        }
        return (true, "Đã tăng âm lượng lên rồi nhé.".to_string());
    }
    if !t.contains("cửa sổ") && !t.contains("màn hình") && VOLUME_DOWN_RE.is_match(&t) {
        if !dry_run {
            if !adjust_system_volume("10%-") {
                return (true, "Không thể giảm âm lượng hệ thống lúc này.".to_string());
            }
            if let Some((cur, _)) = get_system_volume_status() {
                return (true, format!("Đã giảm âm lượng xuống mức {} phần trăm.", cur));
            }
        }
        return (true, "Đã giảm âm lượng cho bạn.".to_string());
    }

    // 4. Media
    if MEDIA_INFO_RE.is_match(&t) {
        if dry_run {
            return (true, "Bài hát đang phát là Shape of You của Ed Sheeran.".to_string());
        }
        return (true, get_current_media_track());
    }
    if MEDIA_PAUSE_RE.is_match(&t) || t == "dừng lại" || t == "tạm dừng" || t == "tắt nhạc" {
        if !dry_run {
            media_pause();
        }
        return (true, "Đã tạm dừng phát nhạc.".to_string());
    }
    if MEDIA_PLAY_RE.is_match(&t) {
        if !dry_run {
            media_play();
        }
        return (true, "Đã tiếp tục phát nhạc nhé.".to_string());
    }
    if MEDIA_NEXT_RE.is_match(&t) {
        if !dry_run {
            media_next();
        }
        return (true, "Đã chuyển sang bài tiếp theo cho bạn.".to_string());
    }
    if MEDIA_PREV_RE.is_match(&t) {
        if !dry_run {
            media_previous();
        }
        return (true, "Đã quay lại bài trước rồi nhé.".to_string());
    }

    // 4.1. Hardware Controls (Wi-Fi & Bluetooth)
    if WIFI_ON_RE.is_match(&t) {
        if !dry_run {
            set_wifi_state(true);
        }
        return (true, "Đã bật kết nối Wi-Fi cho bạn rồi nhé.".to_string());
    }
    if WIFI_OFF_RE.is_match(&t) {
        if !dry_run {
            set_wifi_state(false);
        }
        return (true, "Đã tắt Wi-Fi.".to_string());
    }
    if BT_ON_RE.is_match(&t) {
        if !dry_run {
            set_bluetooth_state(true);
        }
        return (true, "Đã bật Bluetooth.".to_string());
    }
    if BT_OFF_RE.is_match(&t) {
        if !dry_run {
            set_bluetooth_state(false);
        }
        return (true, "Đã tắt Bluetooth.".to_string());
    }

    // 4.2. ASUS Fan Profiles
    if ASUS_TURBO_RE.is_match(&t) {
        if dry_run {
            return (true, "Đã chuyển sang chế độ Hiệu năng cao Turbo cho bạn.".to_string());
        }
        return (true, set_asus_profile("Performance"));
    }
    if ASUS_QUIET_RE.is_match(&t) {
        if dry_run {
            return (true, "Đã chuyển sang chế độ Yên tĩnh tiết kiệm pin.".to_string());
        }
        return (true, set_asus_profile("Quiet"));
    }
    if ASUS_BALANCED_RE.is_match(&t) {
        if dry_run {
            return (true, "Đã chuyển về chế độ Cân bằng mượt mà.".to_string());
        }
        return (true, set_asus_profile("Balanced"));
    }

    // 5. Brightness
    if BRIGHTNESS_UP_RE.is_match(&t) {
        if dry_run {
            return (true, "Đã tăng độ sáng màn hình rồi nhé.".to_string());
        }
        if adjust_brightness("+10%") {
            return (true, "Đã tăng độ sáng màn hình rồi nhé.".to_string());
        }
        return (true, "Không thể chỉnh độ sáng màn hình trên thiết bị này.".to_string());
    }
    if BRIGHTNESS_DOWN_RE.is_match(&t) {
        if dry_run {
            return (true, "Đã giảm độ sáng màn hình cho bạn.".to_string());
        }
        if adjust_brightness("10%-") {
            return (true, "Đã giảm độ sáng màn hình cho bạn.".to_string());
        }
        return (true, "Không thể chỉnh độ sáng màn hình trên thiết bị này.".to_string());
    }

    // 6. Sleep (Lock + Suspend), Lock screen & Screenshot
    if SLEEP_PC_RE.is_match(&t) {
        if !dry_run {
            request_lock_and_sleep();
        }
        return (
            true,
            "Đang khóa màn hình và đưa máy về chế độ ngủ cho bạn nhé.".to_string(),
        );
    }
    if LOCK_SCREEN_RE.is_match(&t) {
        if !dry_run {
            lock_screen();
        }
        return (true, "Đang khóa màn hình máy tính cho bạn nhé.".to_string());
    }
    if SCREENSHOT_RE.is_match(&t) {
        let mode = if t.contains("toàn") { "full" } else { "region" };
        if dry_run {
            return (true, "Đã kích hoạt chụp ảnh màn hình cho bạn.".to_string());
        }
        return (true, take_screenshot(mode));
    }

    // 6.0.1. UI Theme (Light / Dark / Auto)
    if THEME_LIGHT_RE.is_match(&t) {
        if dry_run {
            return (true, "Đã chuyển giao diện sang chế độ sáng.".to_string());
        }
        set_global_theme_mode(ThemeMode::Light);
        return (true, "Đã chuyển giao diện trợ lý sang chế độ sáng.".to_string());
    }
    if THEME_DARK_RE.is_match(&t) {
        if dry_run {
            return (true, "Đã chuyển giao diện sang chế độ tối.".to_string());
        }
        set_global_theme_mode(ThemeMode::Dark);
        return (true, "Đã chuyển giao diện trợ lý sang chế độ tối.".to_string());
    }
    if THEME_AUTO_RE.is_match(&t) {
        if dry_run {
            return (true, "Đã chuyển giao diện sang tự động theo hệ thống.".to_string());
        }
        let eff = set_global_theme_mode(ThemeMode::Auto);
        let eff_vi = if eff == "light" { "sáng" } else { "tối" };
        return (
            true,
            format!("Đã chuyển giao diện sang tự động theo hệ thống (hiện tại: {}).", eff_vi),
        );
    }
    if OPEN_SETTINGS_RE.is_match(&t) {
        if dry_run {
            return (true, "Đang mở bảng tinh chỉnh trợ lý trên Overlay.".to_string());
        }
        request_open_settings();
        return (
            true,
            "Đang mở bảng tinh chỉnh giao diện và giọng nói trên Overlay cho bạn.".to_string(),
        );
    }

    // 6.1. Close all apps
    if CLOSE_ALL_APPS_RE.is_match(&t) {
        return close_all_open_apps(dry_run);
    }
    // 6.2. Close tab
    if CLOSE_ACTIVE_TAB_RE.is_match(&t) {
        return close_active_tab(dry_run);
    }
    // 6.2.1. Close window
    if CLOSE_ACTIVE_WINDOW_RE.is_match(&t) {
        return close_active_window(dry_run);
    }

    // 6.5. Close specific app by name
    if let Some(caps) = CLOSE_APP_MATCH_RE.captures(&t) {
        if let Some(m) = caps.get(1) {
            let target = m.as_str().trim();
            let excluded = [
                "hẹn giờ", "báo thức", "nhạc", "wifi", "bluetooth", "âm thanh", "tiếng",
                "màn hình", "máy", "cửa sổ", "nó", "cái này", "lại", "đi", "nhé", "nha",
            ];
            if !excluded.iter().any(|&e| target.contains(e)) {
                return close_specific_app(target, app_index, dry_run);
            }
        }
    }

    // 6.6. Fullscreen / Maximize
    if FULLSCREEN_ON_RE.is_match(&t) {
        if dry_run {
            return (true, "Đã phóng to tối đa cửa sổ cho bạn rồi nhé.".to_string());
        }
        return set_window_fullscreen(true);
    }
    if FULLSCREEN_OFF_RE.is_match(&t) {
        if dry_run {
            return (true, "Đã đưa cửa sổ về kích thước tiêu chuẩn.".to_string());
        }
        return set_window_fullscreen(false);
    }

    // 6.7. Split layout
    if SPLIT_TOGGLE_RE.is_match(&t) {
        if dry_run {
            return (true, "Đã đổi hướng chia màn hình cho bạn rồi nhé.".to_string());
        }
        return toggle_hyprland_split();
    }
    if SPLIT_5050_RE.is_match(&t) {
        if dry_run {
            return (true, "Đã chia đều màn hình tỷ lệ 50 50 cho bạn rồi nhé.".to_string());
        }
        return set_hyprland_split_ratio("1.0");
    }
    if SPLIT_7030_RE.is_match(&t) {
        if dry_run {
            return (true, "Đã điều chỉnh cửa sổ chiếm 70% màn hình cho bạn rồi nhé.".to_string());
        }
        return set_hyprland_split_ratio("1.4");
    }

    // 6.8. Presets
    if t.contains("lập trình") || t.contains("code") || t.contains("coding") {
        if t.contains("chế độ") || t.contains("bật chế độ") {
            return apply_workspace_preset("coding", app_index, dry_run);
        }
    }
    if t.contains("giải trí") || t.contains("thư giãn") {
        if t.contains("chế độ") || t.contains("bật chế độ") {
            return apply_workspace_preset("entertainment", app_index, dry_run);
        }
    }

    // 7. Hardware & Dev
    if let Some(caps) = KILL_PORT_RE.captures(&t) {
        if let Some(p) = caps.get(1) {
            if let Ok(port) = p.as_str().parse::<u16>() {
                if dry_run {
                    return (true, format!("Đã giải phóng cổng {}.", port));
                }
                return (true, kill_port_process(port));
            }
        }
    }
    if let Some(caps) = CHECK_PORT_RE.captures(&t) {
        if let Some(p) = caps.get(1) {
            if let Ok(port) = p.as_str().parse::<u16>() {
                if dry_run {
                    return (true, format!("Cổng {} đang trống.", port));
                }
                return (true, check_port_status(port));
            }
        }
    }
    if DOCKER_RE.is_match(&t) {
        if dry_run {
            return (true, "Docker hiện có 2 container đang chạy.".to_string());
        }
        return (true, check_docker_containers());
    }
    if JAVA_VERSION_RE.is_match(&t) {
        if dry_run {
            return (true, "Hệ thống đang cài đặt OpenJDK 21 LTS.".to_string());
        }
        return (true, check_java_version());
    }
    if HARDWARE_INFO_RE.is_match(&t) {
        if dry_run {
            return (
                true,
                "Cấu hình máy tính: Ubuntu 26.04, CPU Intel Core i5, 12 luồng, RAM đang dùng 4.2 GB trên 16.0 GB, ổ cứng gốc dùng 120.0 GB trên 256.0 GB.".to_string(),
            );
        }
        return (true, get_system_hardware_info());
    }
    if UPTIME_INFO_RE.is_match(&t) {
        if dry_run {
            return (true, "Máy đã bật được 1 giờ 50 phút.".to_string());
        }
        return (true, get_uptime_info());
    }
    if DISK_INFO_RE.is_match(&t) {
        if dry_run {
            return (
                true,
                "Ổ cứng gốc đang dùng 120.0 GB trên tổng số 256.0 GB, còn trống 136.0 GB.".to_string(),
            );
        }
        return (true, get_disk_info());
    }
    if CPU_INFO_RE.is_match(&t) {
        if dry_run {
            return (true, "CPU Intel Core i5 đang hoạt động ổn định.".to_string());
        }
        return (true, get_cpu_info());
    }
    if RAM_INFO_RE.is_match(&t) {
        if dry_run {
            return (
                true,
                "Bộ nhớ RAM đang sử dụng 4.2 GB trên tổng số 16.0 GB.".to_string(),
            );
        }
        return (true, get_ram_info());
    }

    // 8. Math calculation
    if let Some(math_ans) = parse_simple_math(&t) {
        return (true, math_ans);
    }

    // 9. Weather
    if WEATHER_RE.is_match(&t) {
        if dry_run {
            return (true, "Thời tiết hiện tại 28 độ C, trời quang mây tạnh.".to_string());
        }
        let loc = t
            .split_once("ở ")
            .or_else(|| t.split_once("tại "))
            .map(|(_, rest)| rest.trim())
            .unwrap_or("");
        return (true, get_weather_info(loc));
    }

    // 10. YouTube Search
    if let Some(caps) = YT_SEARCH_RE1.captures(&t).or_else(|| YT_SEARCH_RE2.captures(&t)) {
        if let Some(q) = caps.get(1) {
            let query = q.as_str().trim();
            if !query.is_empty() {
                if !dry_run {
                    return (true, open_youtube_search(query));
                }
                return (true, format!("Đang mở {} trên YouTube cho bạn.", query));
            }
        }
    }

    // 11. Google Search (chỉ mở tab trình duyệt nếu là lệnh mở tìm kiếm trực tiếp,
    // không chặn các câu hỏi nhờ AI tra cứu đọc câu trả lời)
    if let Some(caps) = GOOGLE_SEARCH_RE.captures(&t) {
        if let Some(q) = caps.get(1) {
            let query = q.as_str().trim();
            let is_explicit_google = t.contains("google");
            let is_conversational_qa = [
                "xem ", "là ai", "là gì", "năm nào", "bao nhiêu", "thế nào",
                "tại sao", "vì sao", "trả lời", "tóm tắt", "ngắn gọn", "giải thích",
            ]
            .iter()
            .any(|&kw| t.contains(kw));

            if !query.is_empty() && query != "thông tin" && (is_explicit_google || !is_conversational_qa) {
                if !dry_run {
                    return (true, open_google_search(query));
                }
                return (true, format!("Đang tìm kiếm {} trên Google cho bạn.", query));
            }
        }
    }

    // 12. App Launcher & Web Shortcuts (Ưu tiên App -> Binary -> Web URL)
    if let Some(app) = match_app(&t, app_index) {
        if !dry_run {
            launch_desktop_app(app);
        }
        return (true, format!("Đã mở {} cho bạn rồi nhé.", app.name));
    }
    if OPEN_TRIGGER_RE.is_match(&t) {
        if let Some(caps) = OPEN_APP_MATCH_RE.captures(&t) {
            if let Some(m) = caps.get(1) {
                let target = m.as_str().trim();
                let mut clean_target = target
                    .trim_start_matches("trang web ")
                    .trim_start_matches("trang ")
                    .trim_start_matches("web ")
                    .trim_start_matches("cái ")
                    .trim_start_matches("ứng dụng ")
                    .trim_start_matches("phần mềm ")
                    .trim_start_matches("app ")
                    .trim();

                let trailing_suffixes = [
                    " giúp tôi", " giúp mình", " hộ tôi", " hộ mình",
                    " cho tôi", " cho mình", " lên đi", " lên nhé",
                    " lên", " đi nhé", " đi", " nhé", " nha", " với", " với nhé", " ạ",
                ];
                for suf in trailing_suffixes {
                    if clean_target.ends_with(suf) {
                        clean_target = clean_target[..clean_target.len() - suf.len()].trim();
                    }
                }

                // 1) Khớp Desktop App
                if let Some(app) = match_app(clean_target, app_index) {
                    if !dry_run {
                        launch_desktop_app(app);
                    }
                    return (true, format!("Đã mở {} cho bạn rồi nhé.", app.name));
                }

                // 2) Khớp Binary cài sẵn trong PATH
                if let Some(bin) = try_launch_known_binary(clean_target) {
                    return (true, format!("Đã mở {} cho bạn rồi nhé.", bin));
                }

                // 3) Khớp Web URL Shortcuts
                if let Some(link) = GLOBAL_CONFIG.url_shortcuts.get(clean_target) {
                    if !dry_run {
                        open_url(link);
                    }
                    let name = GLOBAL_CONFIG
                        .url_display_names
                        .get(clean_target)
                        .cloned()
                        .unwrap_or_else(|| clean_target.to_string());
                    return (true, format!("Đã mở {} cho bạn rồi nhé.", name));
                }
            }
        }
        if let Some(app) = find_app_in_text(&t, app_index) {
            if !dry_run {
                launch_desktop_app(app);
            }
            return (true, format!("Đã mở {} cho bạn rồi nhé.", app.name));
        }
    }

    // Web URL Shortcuts dự phòng cho các tên gọi trực tiếp (vd: "facebook", "mở github")
    for (site, link) in GLOBAL_CONFIG.url_shortcuts.iter() {
        let open_phrases = [
            format!("mở {}", site),
            format!("mà {}", site),
            format!("mờ {}", site),
            format!("bật {}", site),
            format!("vào {}", site),
            format!("truy cập {}", site),
            site.to_string(),
        ];
        if open_phrases.iter().any(|p| t == *p) {
            if !dry_run {
                open_url(link);
            }
            let name = GLOBAL_CONFIG
                .url_display_names
                .get(site)
                .cloned()
                .unwrap_or_else(|| site.clone());
            return (true, format!("Đã mở {} cho bạn rồi nhé.", name));
        }
    }

    // 15. Timers & Alarms
    if TIMER_CANCEL_RE.is_match(&t) {
        return (true, TIMER_MANAGER.cancel_all());
    }
    if TIMER_CHECK_RE.is_match(&t) {
        return (true, TIMER_MANAGER.check_timers());
    }
    if let Some(caps) = ALARM_ADD_RE.captures(&t) {
        if let Some(h) = caps.get(1) {
            if let Ok(mut hr) = h.as_str().parse::<u32>() {
                let mn = caps
                    .get(2)
                    .and_then(|m| m.as_str().parse::<u32>().ok())
                    .unwrap_or(0);
                if let Some(period) = caps.get(3).map(|m| m.as_str()) {
                    match period {
                        "chiều" | "tối" if hr < 12 => hr += 12,
                        "sáng" if hr == 12 => hr = 0,
                        _ => {}
                    }
                }
                if hr > 23 || mn > 59 {
                    return (
                        true,
                        "Giờ báo thức không hợp lệ, bạn nói lại giúp tôi nhé.".to_string(),
                    );
                }
                let label = caps.get(4).map(|m| m.as_str()).unwrap_or("");
                if dry_run {
                    return (true, format!("Đã cài báo thức lúc {} giờ {} phút.", hr, mn));
                }
                return (true, TIMER_MANAGER.add_alarm(hr, mn, label));
            }
        }
    }
    if let Some(caps) = TIMER_ADD_RE.captures(&t).or_else(|| TIMER_SHORT_RE.captures(&t)) {
        if let Some(v) = caps.get(1) {
            if let Ok(val) = v.as_str().parse::<f64>() {
                let unit = caps.get(2).map(|m| m.as_str()).unwrap_or("phút");
                let raw_label = caps.get(3).map(|m| m.as_str().trim()).unwrap_or("");
                let clean_label = if matches!(
                    raw_label,
                    "" | "nữa" | "đi" | "nhé" | "nha" | "giúp tôi" | "cho tôi" | "giúp mình"
                ) {
                    if t.contains("báo thức") {
                        "Báo thức"
                    } else {
                        ""
                    }
                } else {
                    raw_label
                };
                let mins = match unit {
                    "tiếng" | "giờ" => val * 60.0,
                    "giây" => val / 60.0,
                    _ => val,
                };
                if dry_run {
                    return (true, format!("Đã đặt {} {} {}.", if clean_label == "Báo thức" { "báo thức" } else { "hẹn giờ" }, val, unit));
                }
                return (true, TIMER_MANAGER.add_timer(mins, clean_label));
            }
        }
    }

    // 16. Notes & Persistent Memory
    if [
        "xóa hết ghi chú",
        "xóa toàn bộ ghi chú",
        "xoá hết ghi chú",
        "xoá toàn bộ ghi chú",
    ]
    .iter()
    .any(|&kw| t.contains(kw))
    {
        return (
            true,
            if dry_run {
                "Đã xóa toàn bộ ghi chú của bạn.".to_string()
            } else {
                MemoryManager::global().clear_notes()
            },
        );
    }
    if let Some(rest) = t
        .strip_prefix("xóa ghi chú ")
        .or_else(|| t.strip_prefix("xoá ghi chú "))
        .or_else(|| t.strip_prefix("bỏ ghi chú "))
    {
        let target = rest.trim();
        if !target.is_empty() {
            return (
                true,
                if dry_run {
                    format!("Đã xóa ghi chú '{}'.", target)
                } else {
                    MemoryManager::global().remove_note(target)
                },
            );
        }
    }
    if t.contains("đọc ghi chú") || t.contains("xem ghi chú") || t == "ghi chú của tôi" {
        return (
            true,
            if dry_run {
                "Danh sách các ghi chú của bạn.".to_string()
            } else {
                MemoryManager::global().read_notes()
            },
        );
    }
    if [
        "bạn nhớ gì về tôi",
        "xem thông tin đã nhớ",
        "liệt kê thông tin đã nhớ",
        "bộ nhớ dài hạn",
    ]
    .iter()
    .any(|&kw| t.contains(kw))
    {
        return (
            true,
            if dry_run {
                "Những thông tin dài hạn tôi đang nhớ về bạn.".to_string()
            } else {
                MemoryManager::global().list_facts()
            },
        );
    }
    if let Some(rest) = t
        .strip_prefix("quên thông tin ")
        .or_else(|| t.strip_prefix("xóa thông tin "))
        .or_else(|| t.strip_prefix("hãy quên "))
    {
        let target = rest.trim();
        if !target.is_empty() {
            return (
                true,
                if dry_run {
                    format!("Đã quên thông tin liên quan đến '{}'.", target)
                } else {
                    MemoryManager::global().forget_fact(target)
                },
            );
        }
    }
    if let Some((_, rest)) = t.split_once("ghi chú ") {
        let note = rest.trim();
        if !note.is_empty() {
            if dry_run {
                return (true, format!("Đã lưu ghi chú '{}'.", note));
            }
            return (true, MemoryManager::global().add_note(note));
        }
    }
    if let Some(rest) = t
        .strip_prefix("hãy nhớ rằng ")
        .or_else(|| t.strip_prefix("hãy nhớ "))
        .or_else(|| t.strip_prefix("ghi nhớ "))
        .or_else(|| t.strip_prefix("nhớ giúp tôi "))
        .or_else(|| t.strip_prefix("nhớ rằng "))
        .or_else(|| t.strip_prefix("nhớ "))
    {
        let fact = rest.trim();
        if !fact.is_empty() && !fact.starts_with("gì") && !fact.starts_with("lại") {
            if dry_run {
                return (true, format!("Tôi đã ghi nhớ '{}'.", fact));
            }
            return (true, MemoryManager::global().add_fact(fact));
        }
    }

    // 17.5. Fuzzy Homophone Fallback
    if !is_retry {
        if let Some((canon, _)) = fuzzy_match_canonical_action(&t, 0.82) {
            let (ok, rep) =
                fast_path_nlu_internal(canon, app_index, dry_run, true, allow_clarify_fallback);
            if ok {
                return (true, rep);
            }
        }
    }

    // 18. Smart Anti-Leak Guard
    if allow_clarify_fallback {
        let question_signals = [
            "là gì", "tại sao", "như thế nào", "sao lại", "thế nào", "bao nhiêu", "ở đâu", "khi nào",
            "mấy", "giải thích", "hướng dẫn", "phân tích", "so sánh", "nghĩa là", "có phải", "viết",
            "tạo", "làm sao", "code", "thuật toán", "lập trình", "ai là", "thế nào là",
        ];
        let is_knowledge = question_signals.iter().any(|&s| t.contains(s))
            || [" không", " hả", " nhỉ", " chứ", " thế", " vậy"]
                .iter()
                .any(|&e| t.ends_with(e));

        if !is_knowledge {
            let words: Vec<&str> = t.split_whitespace().collect();
            let action_verbs = [
                "mở", "bật", "chạy", "vào", "nghe", "tắt", "đóng", "thoát", "kill", "phóng to",
                "thu nhỏ",
            ];
            if let Some(&first) = words.first() {
                // Chỉ chặn khi câu chỉ có 1-2 từ cụt lủn (vd: "mở", "mở cái", "bật"), còn lại để LLM xử lý
                if action_verbs.contains(&first) && words.len() <= 2 {
                    return (
                        true,
                        "Dạ, tôi chưa nghe rõ tên ứng dụng hoặc câu lệnh bạn yêu cầu. Bạn nói lại giúp tôi nhé?".to_string(),
                    );
                }
            }
        }
    }

    (false, String::new())
}

fn is_file_operation_intent(t: &str) -> bool {
    if t.contains("google")
        || t.contains("youtube")
        || t.contains("quản lý tệp")
        || t.contains("hẹn giờ")
        || t.contains("báo thức")
        || t.contains("đếm ngược")
        || t.contains("cổng")
        || t.contains("port")
        || t.contains("ghi chú")
    {
        return false;
    }
    if matches!(t, "mở tệp" | "mở files" | "tệp") {
        return false;
    }
    let file_nouns = [
        "file", "tệp", "tập tin", "thư mục", "folder", "home/", "~/", ".txt", ".md", ".pdf",
        ".doc", ".docx", ".php", ".sql", ".rs", ".json", ".yaml", ".toml", ".py", ".bak",
    ];
    if file_nouns.iter().any(|&n| t.contains(n)) {
        return true;
    }
    t.contains("đổi tên")
        || ((t.contains("tài liệu") || t.starts_with("xóa ") || t.starts_with("xoá "))
            && ["tìm", "tạo", "sửa", "xóa", "xoá", "đọc", "đổi tên", "mở", "kiểm tra", "home"]
                .iter()
                .any(|&v| t.contains(v)))
}

fn parse_simple_math(text: &str) -> Option<String> {
    let t = text.trim();
    let caps = SIMPLE_MATH_RE.captures(t)?;
    let a: f64 = caps.get(1)?.as_str().parse().ok()?;
    let op = caps.get(2)?.as_str();
    let b: f64 = caps.get(3)?.as_str().parse().ok()?;

    let res = match op {
        "+" | "cộng" => a + b,
        "-" | "trừ" => a - b,
        "*" | "x" | "×" | "nhân" => a * b,
        "/" | "÷" | "chia" => {
            if b.abs() < 1e-9 {
                return Some("Không thể chia cho số không bạn nhé.".to_string());
            }
            a / b
        }
        _ => return None,
    };

    if (res - res.round()).abs() < 1e-9 {
        Some(format!("Kết quả của phép tính là {}.", res.round() as i64))
    } else {
        Some(format!("Kết quả của phép tính là {:.2}.", res))
    }
}

fn handle_fast_voice_command(t: &str, dry_run: bool) -> Option<String> {
    if [
        "âm lượng",
        "độ sáng",
        "quạt",
        "file",
        "tệp",
        "tập tin",
        "thư mục",
        "tài liệu",
        "home/",
        "~/",
    ]
    .iter()
    .any(|&kw| t.contains(kw))
    {
        return None;
    }

    let is_voice_list_query = [
        "danh sách giọng",
        "các giọng đọc",
        "các giọng nói",
        "có những giọng nào",
        "có mấy giọng",
        "đang dùng giọng nào",
        "đang dùng giọng gì",
        "đang nói giọng nào",
        "đang nói giọng gì",
        "giọng hiện tại",
        "kiểm tra giọng",
    ]
    .iter()
    .any(|&kw| t.contains(kw));
    if is_voice_list_query {
        return Some(if dry_run {
            "Hiện đang dùng giọng Ngọc Lan (Nữ, tốc độ 1.15 lần).".to_string()
        } else {
            list_available_voices_summary()
        });
    }

    let has_speech_subject = t.contains("đọc") || t.contains("nói") || t.contains("giọng");
    if has_speech_subject {
        let is_speed_reset = (t.contains("tốc độ")
            && (t.contains("mặc định") || t.contains("bình thường") || t.contains("khôi phục")))
            || ((t.contains("đọc bình thường") || t.contains("nói bình thường"))
                && !t.contains("giọng"));
        if is_speed_reset {
            return Some(if dry_run {
                "Đã đặt tốc độ đọc về mức mặc định 1.15 lần.".to_string()
            } else {
                set_voice_speed(1.15)
            });
        }

        let is_speed_up = t.contains("nhanh hơn")
            || t.contains("nhanh lên")
            || t.contains("nhanh chút")
            || (t.contains("tăng tốc độ") && !t.contains("mạng"));
        if is_speed_up {
            return Some(if dry_run {
                "Đã tăng tốc độ đọc lên mức 1.30 lần.".to_string()
            } else {
                adjust_voice_speed(0.15)
            });
        }

        let is_speed_down = t.contains("chậm lại")
            || t.contains("chậm hơn")
            || t.contains("chậm xuống")
            || t.contains("chậm chút")
            || t.contains("giảm tốc độ");
        if is_speed_down {
            return Some(if dry_run {
                "Đã giảm tốc độ đọc xuống mức 1.00 lần.".to_string()
            } else {
                adjust_voice_speed(-0.15)
            });
        }
    }

    if !t.contains("giọng")
        || [
            "là gì",
            "tại sao",
            "như thế nào",
            "thế nào",
            "giải thích",
            "tìm hiểu",
            "dịch ",
        ]
        .iter()
        .any(|&kw| t.contains(kw))
    {
        return None;
    }

    let explicit_switch = [
        "đổi giọng",
        "thay đổi giọng",
        "chuyển giọng",
        "đổi sang giọng",
        "chuyển sang giọng",
        "đổi về giọng",
        "về giọng",
        "sang giọng",
        "nói bằng giọng",
        "nói giọng",
        "đọc bằng giọng",
        "đọc giọng",
        "dùng giọng",
        "chọn giọng",
        "đặt giọng",
        "bật giọng",
    ]
    .iter()
    .any(|&kw| t.contains(kw));

    let short_named_voice = t.split_whitespace().count() <= 7
        && [
            "giọng nam",
            "giọng nữ",
            "miền nam",
            "nam bộ",
            "ngọc lan",
            "minh anh",
            "quang huy",
            "thu hà",
            "thu ha",
            "yến nhi",
            "yen nhi",
            "thanh niên",
            "phổ thông",
            "giọng cũ",
            "giọng mặc định",
            "giọng khác",
        ]
        .iter()
        .any(|&kw| t.contains(kw));

    if explicit_switch || short_named_voice {
        let query = if (t.contains("sang nam") || t.contains("thành nam") || t.contains("về nam"))
            && !t.contains("miền nam")
            && !t.contains("nam bộ")
        {
            "giọng nam"
        } else if t.contains("sang nữ") || t.contains("thành nữ") || t.contains("về nữ") {
            "giọng nữ"
        } else {
            t
        };

        return Some(if dry_run {
            format!("Đã chuyển đổi giọng đọc theo yêu cầu '{}'.", query)
        } else {
            set_voice_by_query(query).unwrap_or_else(|e| e)
        });
    }

    None
}

/// Kiểm tra nhanh các thao tác nhạy cảm bằng giọng nói cần xác thực chủ nhân tầng 2
/// (xóa tệp, khóa màn hình, ngủ/tắt máy, xóa hoặc ghi đè hồ sơ giọng nói).
pub fn is_sensitive_voice_command(user_text: &str) -> bool {
    let cleaned = clean_user_input(user_text);
    let norm: String = cleaned.nfkc().collect();
    let t = MULTI_SPACE_RE
        .replace_all(norm.to_lowercase().trim().trim_end_matches(['.', '!', '?']), " ")
        .to_string();

    if t.is_empty() {
        return false;
    }

    if SLEEP_PC_RE.is_match(&t) || LOCK_SCREEN_RE.is_match(&t) {
        return true;
    }

    if has_pending_delete()
        && [
            "duyệt xóa",
            "xác nhận xóa",
            "đồng ý xóa",
            "ok xóa",
            "ok xóa đi",
            "xóa đi",
            "duyệt",
            "xác nhận",
            "đồng ý",
        ]
        .iter()
        .any(|&p| t == p || t.starts_with(&format!("{} ", p)))
    {
        return true;
    }

    let is_delete_phrase = (t.contains("xóa ") || t.contains("xoá "))
        && !t.contains("là gì")
        && !t.contains("làm sao");
    if is_delete_phrase {
        return true;
    }

    [
        "xóa hồ sơ giọng",
        "xoá hồ sơ giọng",
        "xóa giọng chủ nhân",
        "hủy hồ sơ giọng",
        "tắt nhận diện giọng",
        "đặt lại hồ sơ giọng",
        "đăng ký lại giọng",
        "đăng ký giọng",
        "học giọng",
    ]
    .iter()
    .any(|&kw| t.contains(kw))
}

fn handle_owner_voice_command(t: &str, dry_run: bool) -> Option<String> {
    let is_question = ["là gì", "tại sao", "như thế nào", "thế nào", "cách nào"]
        .iter()
        .any(|&q| t.contains(q));
    if is_question {
        return None;
    }

    if [
        "kiểm tra hồ sơ giọng",
        "trạng thái giọng chủ nhân",
        "trạng thái hồ sơ giọng",
        "đã đăng ký giọng chưa",
        "hồ sơ giọng chủ nhân",
    ]
    .iter()
    .any(|&kw| t.contains(kw))
    {
        return Some(if dry_run {
            "Đang kiểm tra trạng thái hồ sơ giọng chủ nhân.".to_string()
        } else {
            owner_profile_status_summary()
        });
    }

    if [
        "xóa hồ sơ giọng",
        "xoá hồ sơ giọng",
        "xóa giọng chủ nhân",
        "xoá giọng chủ nhân",
        "hủy hồ sơ giọng",
        "đặt lại hồ sơ giọng",
        "tắt nhận diện giọng",
        "tắt phân biệt giọng",
    ]
    .iter()
    .any(|&kw| t.contains(kw))
    {
        if dry_run {
            return Some("Đã xóa hồ sơ giọng chủ nhân.".to_string());
        }
        return Some(match reset_saved_owner_profile() {
            Ok(true) => "Đã xóa hồ sơ giọng chủ nhân. Trợ lý sẽ lắng nghe bình thường cho tới khi bạn đăng ký lại.".to_string(),
            Ok(false) => "Hiện chưa có hồ sơ giọng chủ nhân nào được lưu để xóa.".to_string(),
            Err(e) => e,
        });
    }

    if [
        "đăng ký lại giọng",
        "đăng ký giọng chủ nhân",
        "đăng ký giọng nói",
        "đăng ký giọng",
        "học giọng chủ nhân",
        "học giọng nói",
        "cài đặt giọng chủ nhân",
        "ghi nhớ giọng nói",
    ]
    .iter()
    .any(|&kw| t.contains(kw))
    {
        if !dry_run {
            request_voice_enrollment();
        }
        return Some(
            "Chuẩn bị bắt đầu quy trình đăng ký giọng chủ nhân qua 5 lần gọi Alexa nhé.".to_string(),
        );
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_utf8_slices_and_alarm_period() {
        let app_index = build_app_index();
        // Các câu này từng gây panic vì cắt sai byte UTF-8
        let (ok1, _) = fast_path_nlu("thời tiết ở đà lạt", &app_index, true);
        let (ok2, _) = fast_path_nlu("thời tiết tại nha trang", &app_index, true);
        let (ok3, r3) = fast_path_nlu("ghi chú mua sữa tươi", &app_index, true);
        let (ok4, r4) = fast_path_nlu("hãy nhớ sinh nhật mẹ", &app_index, true);
        let (ok5, r5) = fast_path_nlu("đặt báo thức 7 giờ tối", &app_index, true);

        assert!(ok1 && ok2 && ok3 && ok4 && ok5);
        assert!(r3.contains("mua sữa tươi"));
        assert!(r4.contains("sinh nhật mẹ"));
        assert!(r5.contains("19 giờ 0 phút"), "Got: {}", r5);
    }

    #[test]
    fn test_all_benchmark_commands() {
        let app_index = build_app_index();
        let commands = [
            "tăng âm lượng 20%",
            "giảm âm lượng",
            "tắt tiếng",
            "bật tiếng",
            "tăng độ sáng màn hình",
            "giảm độ sáng",
            "bật wifi",
            "tắt bluetooth",
            "chế độ turbo",
            "chế độ im lặng",
            "pin còn bao nhiêu",
            "kiểm tra ram",
            "bây giờ là mấy giờ",
            "hôm nay ngày mấy",
            "thời tiết hà nội thế nào",
            "mở visual studio code",
            "mở google chrome",
            "đóng cửa sổ",
            "phóng to màn hình",
            "giải phóng cổng 8080",
            "kiểm tra trạng thái git",
            "kiểm tra docker",
            "phiên bản java",
            "hẹn giờ 5 phút",
            "hủy hẹn giờ",
        ];

        for &cmd in &commands {
            let (handled, reply) = fast_path_nlu(cmd, &app_index, true);
            assert!(
                handled,
                "Command failed to match fast_path_nlu: '{}' (reply: '{}')",
                cmd, reply
            );
        }
    }

    #[test]
    fn test_polite_phrasing_handling() {
        let app_index = build_app_index();
        let (h1, r1) = fast_path_nlu("mở youtube giúp tôi", &app_index, true);
        assert!(h1, "Failed 'mở youtube giúp tôi'");
        assert!(r1.contains("YouTube"));

        let (h2, r2) = fast_path_nlu("mở facebook lên đi", &app_index, true);
        assert!(h2, "Failed 'mở facebook lên đi'");
        assert!(r2.contains("Facebook"));

        let (h3, r3) = fast_path_nlu("làm ơn mở visual studio code giúp mình nhé", &app_index, true);
        assert!(h3, "Failed 'làm ơn mở visual studio code giúp mình nhé'");
        assert!(r3.contains("Visual Studio Code") || r3.contains("code"));

        let (h4, r4) = fast_path_nlu("nhờ bạn mở giúp tôi ứng dụng spotify nhé", &app_index, true);
        assert!(h4, "Failed 'nhờ bạn mở giúp tôi ứng dụng spotify nhé'");
        assert!(r4.to_lowercase().contains("spotify"));

        let (h5, r5) = fast_path_nlu("bạn có thể mở cài đặt được không", &app_index, true);
        assert!(h5, "Failed 'bạn có thể mở cài đặt được không'");
        assert!(r5.to_lowercase().contains("cài đặt") || r5.to_lowercase().contains("settings") || r5.to_lowercase().contains("gnome-control-center"));

        let (h6, r6) = fast_path_nlu("mở giúp mình quản lý tệp đi", &app_index, true);
        assert!(h6, "Failed 'mở giúp mình quản lý tệp đi'");
        assert!(r6.to_lowercase().contains("tệp") || r6.to_lowercase().contains("files") || r6.to_lowercase().contains("nautilus"));
    }

    #[test]
    fn test_browser_and_app_launching() {
        let app_index = build_app_index();

        // 1. Kiểm tra mở trình duyệt (chuẩn, dị âm Whisper "duật", và lịch sự)
        let (b1, r1) = fast_path_nlu("mở trình duyệt", &app_index, true);
        assert!(b1, "Failed 'mở trình duyệt'");
        assert!(r1.to_lowercase().contains("mở") && (r1.to_lowercase().contains("firefox") || r1.to_lowercase().contains("chrome") || r1.to_lowercase().contains("browser")), "Got: {}", r1);

        let (b2, r2) = fast_path_nlu("mở trình duật", &app_index, true);
        assert!(b2, "Failed 'mở trình duật' (Whisper phonetic)");
        assert!(r2.to_lowercase().contains("mở") && (r2.to_lowercase().contains("firefox") || r2.to_lowercase().contains("chrome") || r2.to_lowercase().contains("browser")), "Got: {}", r2);

        let (b3, r3) = fast_path_nlu("mở trình duyệt web giúp tôi nhé", &app_index, true);
        assert!(b3, "Failed 'mở trình duyệt web giúp tôi nhé'");
        assert!(r3.to_lowercase().contains("mở"), "Got: {}", r3);

        let (b4, r4) = fast_path_nlu("lướt web", &app_index, true);
        assert!(b4, "Failed 'lướt web'");
        assert!(r4.to_lowercase().contains("mở"), "Got: {}", r4);

        // 2. Kiểm tra các app phổ biến trên máy
        let (a1, _) = fast_path_nlu("mở dbeaver", &app_index, true);
        assert!(a1, "Failed 'mở dbeaver'");

        let (a2, _) = fast_path_nlu("mở onlyoffice", &app_index, true);
        assert!(a2, "Failed 'mở onlyoffice'");

        let (a3, _) = fast_path_nlu("mở intellij", &app_index, true);
        assert!(a3, "Failed 'mở intellij'");

        let (a4, _) = fast_path_nlu("mở lm studio", &app_index, true);
        assert!(a4, "Failed 'mở lm studio'");

        // 3. Web URL shortcuts mới
        let (w1, rw1) = fast_path_nlu("mở tiktok", &app_index, true);
        assert!(w1, "Failed 'mở tiktok'");
        assert!(rw1.contains("TikTok"));

        let (w2, rw2) = fast_path_nlu("mở canva", &app_index, true);
        assert!(w2, "Failed 'mở canva'");
        assert!(rw2.contains("Canva"));

        // 4. Đảm bảo "mở github" mở đúng GitHub (không khớp nhầm RDNS io.github.*.cpu-x)
        let (gh_ok, gh_rep) = fast_path_nlu("mở github", &app_index, true);
        assert!(gh_ok, "Failed 'mở github'");
        assert!(gh_rep.contains("GitHub"), "Expected GitHub, got: {}", gh_rep);

        // 5. Đảm bảo cắt sạch âm đuôi One-Breath trước lệnh
        let (ob_ok, ob_rep) = fast_path_nlu("xa mở youtube", &app_index, true);
        assert!(ob_ok, "Failed 'xa mở youtube'");
        assert!(ob_rep.contains("YouTube"), "Expected YouTube, got: {}", ob_rep);

        // 6. Đảm bảo câu hỏi tra cứu tri thức nhường sang Deep-Path LLM + search_web thay vì mở tab Google mù quáng
        let (qa_handled, _) = fast_path_nlu("tra cứu xem ngôn ngữ Rust do ai tạo ra", &app_index, true);
        assert!(!qa_handled, "Conversational Q&A should route to Deep-Path LLM");

        let (gg_handled, gg_rep) = fast_path_nlu("tìm giá vàng trên google", &app_index, true);
        assert!(gg_handled);
        assert!(gg_rep.contains("Google"));

        // 7. Các lệnh tìm/hiển thị/đổi tên/yêu cầu xóa trực tiếp xử lý tức thì ở Fast-Path File,
        // còn các câu lệnh phức tạp/tạo/sửa/tóm tắt tệp phải nhường về Deep-Path LLM tool calling
        for fast_file_cmd in [
            "tìm file báo cáo",
            "show file Home Demo",
            "số file demo",
            "đổi tên file nhap thành nhap_v2",
            "xóa file home/demo",
            "xóa home/demo",
            "xóa file test_cu.txt",
        ] {
            let (handled, rep) = fast_path_nlu(fast_file_cmd, &app_index, true);
            assert!(
                handled && !rep.to_lowercase().contains("google"),
                "Fast file command '{}' should be handled deterministically without Google fallback (got handled={}, rep='{}')",
                fast_file_cmd, handled, rep
            );
        }

        for llm_file_cmd in [
            "tìm tài liệu CV rồi đọc nội dung",
            "tạo file ghi_chu.txt",
            "sửa file bao_cao.md",
            "tìm hiểu về giọng nói là gì",
        ] {
            let (handled, _) = fast_path_nlu(llm_file_cmd, &app_index, true);
            assert!(
                !handled,
                "Complex file command '{}' should pass to LLM tools, not Fast-Path",
                llm_file_cmd
            );
        }

        for voice_cmd in [
            "đổi sang giọng nam",
            "đổi giọng sang nam",
            "đổi giọng yến nhi",
            "đọc nhanh hơn",
            "đọc chậm lại",
            "tốc độ đọc mặc định",
            "danh sách giọng nói",
        ] {
            let (handled, reply) = fast_path_nlu(voice_cmd, &app_index, true);
            assert!(
                handled && !reply.is_empty(),
                "Voice command '{}' should be handled on Fast-Path, got: {}",
                voice_cmd,
                reply
            );
        }

        for volume_cmd in [
            "tăng max âm lượng",
            "tăng mát âm lượng",
            "giảm min âm lượng",
            "âm lượng hiện tại bao nhiêu",
            "đặt âm lượng 50%",
            "tăng âm lượng lên 80%",
            "giảm âm lượng 15%",
            "tăng volume",
            "tắt tiếng đi",
            "bật tiếng",
        ] {
            let (handled, reply) = fast_path_nlu(volume_cmd, &app_index, true);
            assert!(
                handled && !reply.is_empty(),
                "Volume command '{}' should be handled on Fast-Path, got: {}",
                volume_cmd,
                reply
            );
        }

        for sleep_cmd in [
            "tắt máy",
            "tắt máy tính đi",
            "tat may",
            "tắt laptop giúp tôi nhé",
            "cho máy ngủ",
            "đưa máy về chế độ ngủ",
            "lock sleep",
            "lock(sleep)",
            "khóa và ngủ",
            "sleep máy tính",
        ] {
            let (handled, reply) = fast_path_nlu(sleep_cmd, &app_index, true);
            assert!(
                handled && reply.contains("chế độ ngủ"),
                "Sleep command '{}' should route to lock+sleep, got handled={}, reply='{}'",
                sleep_cmd,
                handled,
                reply
            );
        }

        // Khóa màn hình thuần túy vẫn chỉ khóa màn hình, không tắt ngủ máy
        let (lock_ok, lock_rep) = fast_path_nlu("khóa màn hình đi", &app_index, true);
        assert!(lock_ok && lock_rep.contains("khóa màn hình") && !lock_rep.contains("chế độ ngủ"));

        // Các câu nói/hỏi không phải lệnh tắt máy tuyệt đối không được sleep nhầm
        for non_sleep in [
            "tắt máy lạnh đi",
            "tôi buồn ngủ quá",
            "chế độ ngủ trên linux là gì",
            "làm sao để tắt máy tính",
        ] {
            let (handled, reply) = fast_path_nlu(non_sleep, &app_index, true);
            assert!(
                !handled || !reply.contains("chế độ ngủ"),
                "Non-sleep phrase '{}' must NOT trigger sleep! got: {}",
                non_sleep,
                reply
            );
        }

        for (cmd, expected_substr) in [
            ("đăng ký giọng nói", "5 lần gọi Alexa"),
            ("đăng ký lại giọng nói", "5 lần gọi Alexa"),
            ("dang ky giong chu nhan", "5 lần gọi Alexa"),
            ("xóa hồ sơ giọng nói", "hồ sơ giọng"),
            ("kiểm tra hồ sơ giọng nói", "hồ sơ giọng"),
        ] {
            let (handled, reply) = fast_path_nlu(cmd, &app_index, true);
            assert!(
                handled && reply.contains(expected_substr),
                "Owner voice cmd '{}' got handled={}, reply='{}'",
                cmd,
                handled,
                reply
            );
        }

        assert!(is_sensitive_voice_command("tắt máy đi"));
        assert!(is_sensitive_voice_command("khóa màn hình"));
        assert!(is_sensitive_voice_command("xóa file demo"));
        assert!(is_sensitive_voice_command("xóa hồ sơ giọng nói"));
        assert!(!is_sensitive_voice_command("mở youtube"));
        assert!(!is_sensitive_voice_command("kiểm tra pin"));

        // 8. Lệnh ghép nhiều vế trong Fast-Path & Quản lý bộ nhớ
        let (cmp_ok, cmp_rep) = fast_path_nlu("tắt wifi rồi giảm âm lượng", &app_index, true);
        assert!(cmp_ok, "Compound fast-path failed: {}", cmp_rep);
        assert!(cmp_rep.contains("Wi-Fi") && cmp_rep.contains("âm lượng"));

        let (cmp2_ok, cmp2_rep) = fast_path_nlu("bật bluetooth và mở youtube", &app_index, true);
        assert!(cmp2_ok, "Compound fast-path #2 failed: {}", cmp2_rep);
        assert!(cmp2_rep.contains("Bluetooth") && cmp2_rep.contains("YouTube"));

        // Câu ghép có vế LLM phức tạp phải giữ nguyên cho LLM, không cắt bừa
        let (non_cmp, _) = fast_path_nlu("tìm tài liệu CV rồi đọc nội dung", &app_index, true);
        assert!(!non_cmp);

        for mem_cmd in [
            "ghi chú mua sách Rust",
            "xem ghi chú",
            "xóa ghi chú số 1",
            "bạn nhớ gì về tôi",
            "quên thông tin sách",
            "Cái báo thức trước đó gần tới chưa?",
            "Đạt báo thức 5 phút.",
            "đặt báo thức 5p",
        ] {
            let (m_ok, _) = fast_path_nlu(mem_cmd, &app_index, true);
            assert!(m_ok, "Memory/Timer NLU command failed: '{}'", mem_cmd);
        }

        for (hw_cmd, expected_substr) in [
            ("Thông tin máy tính của tôi", "Cấu hình máy tính"),
            ("Thông tin chi tiết mấy của tôi?", "Cấu hình máy tính"),
            ("thông tin cấu hình máy tính", "Cấu hình máy tính"),
            ("thông tin máy tin", "Cấu hình máy tính"),
            ("thông số cpu và ram", "Cấu hình máy tính"),
            ("kiểm tra ram", "Bộ nhớ RAM"),
            ("kiểm tra cpu", "CPU"),
            ("kiểm tra ổ cứng", "Ổ cứng gốc"),
            ("máy tính chạy bao lâu", "Máy đã bật được"),
            ("giao diện sáng", "chế độ sáng"),
            ("chế độ tối", "chế độ tối"),
            ("giao diện tự động", "tự động theo hệ thống"),
            ("mở cài đặt trợ lý", "tinh chỉnh"),
            ("tinh chỉnh giao diện", "tinh chỉnh"),
        ] {
            let (hw_ok, hw_rep) = fast_path_nlu(hw_cmd, &app_index, true);
            assert!(
                hw_ok && hw_rep.contains(expected_substr),
                "Hardware cmd '{}' got handled={}, reply='{}'",
                hw_cmd,
                hw_ok,
                hw_rep
            );
        }
    }
}
