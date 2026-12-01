use chrono::{Datelike, Local, Timelike};
use std::fs;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};

pub fn is_hyprland() -> bool {
    std::env::var("HYPRLAND_INSTANCE_SIGNATURE").is_ok()
}

pub fn get_vietnamese_time() -> String {
    let now = Local::now();
    format!("Bây giờ là {} giờ {} phút.", now.hour(), now.minute())
}

pub fn get_vietnamese_date() -> String {
    let now = Local::now();
    let weekday_str = match now.weekday() {
        chrono::Weekday::Mon => "Thứ Hai",
        chrono::Weekday::Tue => "Thứ Ba",
        chrono::Weekday::Wed => "Thứ Tư",
        chrono::Weekday::Thu => "Thứ Năm",
        chrono::Weekday::Fri => "Thứ Sáu",
        chrono::Weekday::Sat => "Thứ Bảy",
        chrono::Weekday::Sun => "Chủ Nhật",
    };
    format!(
        "Hôm nay là {}, ngày {} tháng {} năm {}.",
        weekday_str,
        now.day(),
        now.month(),
        now.year()
    )
}

pub fn get_battery_info() -> String {
    for entry in walkdir::WalkDir::new("/sys/class/power_supply")
        .min_depth(1)
        .max_depth(1)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        let path = entry.path();
        let cap_file = path.join("capacity");
        let status_file = path.join("status");
        if cap_file.exists() {
            if let Ok(cap_raw) = fs::read_to_string(&cap_file) {
                let cap = cap_raw.trim();
                let status = fs::read_to_string(&status_file)
                    .map(|s| s.trim().to_string())
                    .unwrap_or_else(|_| "Discharging".to_string());
                let vi_status = match status.as_str() {
                    "Charging" => "đang sạc pin",
                    "Full" => "đã sạc đầy",
                    _ => "đang dùng pin",
                };
                return format!("Pin hiện tại còn {} phần trăm, máy {}.", cap, vi_status);
            }
        }
    }
    "Không tìm thấy pin laptop hoặc máy tính đang dùng nguồn điện trực tiếp.".to_string()
}

pub fn get_clipboard_content() -> String {
    let commands: &[(&str, &[&str])] = &[
        ("wl-paste", &["--no-newline"]),
        ("xclip", &["-o", "-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--output"]),
    ];

    for &(bin, args) in commands {
        if let Ok(out) = Command::new(bin).args(args).output() {
            if out.status.success() {
                let content = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if content.is_empty() {
                    return "Bộ nhớ tạm hiện đang trống.".to_string();
                }
                // Giới hạn độ dài để TTS không đọc quá lâu nếu clipboard chứa log/code lớn
                let preview: String = content.chars().take(240).collect();
                let suffix = if content.chars().count() > 240 { "..." } else { "" };
                return format!("Nội dung trong bộ nhớ tạm là: {}{}", preview, suffix);
            }
        }
    }

    "Không thể đọc bộ nhớ tạm. Bạn hãy cài thêm wl-clipboard hoặc xclip trên Ubuntu nhé.".to_string()
}

fn clean_hardware_label(raw: &str) -> String {
    raw.replace("(R)", "")
        .replace("(r)", "")
        .replace("(TM)", "")
        .replace("(tm)", "")
        .replace("(C)", "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn read_cpu_model_and_threads() -> (String, usize) {
    let mut model = String::new();
    let mut threads = 0usize;

    if let Ok(cpuinfo) = fs::read_to_string("/proc/cpuinfo") {
        for line in cpuinfo.lines() {
            if line.starts_with("processor") {
                threads += 1;
            } else if model.is_empty() && line.starts_with("model name") {
                if let Some(pos) = line.find(':') {
                    model = clean_hardware_label(line[pos + 1..].trim());
                }
            }
        }
    }

    if model.is_empty() {
        model = "CPU Đa nhân".to_string();
    }
    (model, threads.max(1))
}

fn read_ram_usage_gb() -> (f64, f64) {
    let mut mem_total_kb = 16_000_000u64;
    let mut mem_avail_kb = 8_000_000u64;

    if let Ok(meminfo) = fs::read_to_string("/proc/meminfo") {
        for line in meminfo.lines() {
            if line.starts_with("MemTotal:") {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 2 {
                    mem_total_kb = parts[1].parse().unwrap_or(mem_total_kb);
                }
            } else if line.starts_with("MemAvailable:") {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 2 {
                    mem_avail_kb = parts[1].parse().unwrap_or(mem_avail_kb);
                }
            }
        }
    }

    let mem_used_gb = (mem_total_kb.saturating_sub(mem_avail_kb)) as f64 / 1024.0 / 1024.0;
    let mem_total_gb = mem_total_kb as f64 / 1024.0 / 1024.0;
    (mem_used_gb, mem_total_gb)
}

fn read_os_pretty_name() -> String {
    if let Ok(os_release) = fs::read_to_string("/etc/os-release") {
        for key in ["PRETTY_NAME=", "NAME="] {
            for line in os_release.lines() {
                if let Some(val) = line.strip_prefix(key) {
                    let clean = val.trim().trim_matches('"').trim();
                    if !clean.is_empty() {
                        return clean.to_string();
                    }
                }
            }
        }
    }
    "Linux".to_string()
}

fn parse_uptime_seconds(raw: &str) -> Option<(u64, u64, u64)> {
    let secs_f: f64 = raw.split_whitespace().next()?.parse().ok()?;
    let total_secs = secs_f.max(0.0).floor() as u64;
    let days = total_secs / 86_400;
    let hours = (total_secs % 86_400) / 3_600;
    let mins = (total_secs % 3_600) / 60;
    Some((days, hours, mins))
}

fn format_uptime_vietnamese(days: u64, hours: u64, mins: u64) -> String {
    let mut parts = Vec::new();
    if days > 0 {
        parts.push(format!("{} ngày", days));
    }
    if hours > 0 {
        parts.push(format!("{} giờ", hours));
    }
    if mins > 0 {
        parts.push(format!("{} phút", mins));
    }
    if parts.is_empty() {
        "dưới 1 phút".to_string()
    } else {
        parts.join(" ")
    }
}

fn read_root_disk_gb() -> Option<(f64, f64, f64, String)> {
    let out = Command::new("df").args(["-P", "-k", "/"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let data_line = text.lines().nth(1)?;
    let cols: Vec<&str> = data_line.split_whitespace().collect();
    if cols.len() < 6 {
        return None;
    }
    let total_kb: u64 = cols[cols.len() - 5].parse().ok()?;
    let used_kb: u64 = cols[cols.len() - 4].parse().ok()?;
    let avail_kb: u64 = cols[cols.len() - 3].parse().ok()?;
    let cap_pct = cols[cols.len() - 2].trim().to_string();
    let to_gb = |kb: u64| kb as f64 / 1024.0 / 1024.0;
    Some((to_gb(used_kb), to_gb(avail_kb), to_gb(total_kb), cap_pct))
}

fn parse_gpu_lines(lspci_stdout: &str) -> Option<String> {
    let mut gpus: Vec<String> = Vec::new();
    for line in lspci_stdout.lines() {
        let low = line.to_lowercase();
        if !low.contains("vga compatible controller") && !low.contains("3d controller") {
            continue;
        }
        let Some((_, desc_raw)) = line.split_once(": ") else {
            continue;
        };
        let desc = desc_raw
            .split(" (rev ")
            .next()
            .unwrap_or(desc_raw)
            .trim();
        let vendor = if desc.to_lowercase().contains("nvidia") {
            Some("NVIDIA")
        } else if desc.to_lowercase().contains("intel") {
            Some("Intel")
        } else if desc.to_lowercase().contains("amd") || desc.to_lowercase().contains("radeon") {
            Some("AMD")
        } else {
            None
        };

        let label = if let (Some(l), Some(r)) = (desc.find('['), desc.rfind(']')) {
            if r > l + 1 {
                let bracketed = clean_hardware_label(&desc[l + 1..r]);
                match vendor {
                    Some(v) if !bracketed.to_lowercase().contains(&v.to_lowercase()) => {
                        format!("{} {}", v, bracketed)
                    }
                    _ => bracketed,
                }
            } else {
                clean_hardware_label(desc)
            }
        } else {
            clean_hardware_label(
                &desc
                    .replace("Corporation ", "")
                    .replace("Co., Ltd. ", ""),
            )
        };

        if !label.is_empty() && !gpus.iter().any(|g| g.eq_ignore_ascii_case(&label)) {
            gpus.push(label);
        }
    }

    if gpus.is_empty() {
        None
    } else {
        Some(gpus.join(" và "))
    }
}

fn read_gpu_summary() -> Option<String> {
    if let Ok(out) = Command::new("lspci").output() {
        if out.status.success() {
            if let Some(parsed) = parse_gpu_lines(&String::from_utf8_lossy(&out.stdout)) {
                return Some(parsed);
            }
        }
    }
    if let Ok(out) = Command::new("nvidia-smi")
        .args(["--query-gpu=name", "--format=csv,noheader"])
        .output()
    {
        if out.status.success() {
            let names: Vec<String> = String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(|l| clean_hardware_label(l.trim()))
                .filter(|l| !l.is_empty())
                .collect();
            if !names.is_empty() {
                return Some(names.join(" và "));
            }
        }
    }
    None
}

pub fn get_cpu_info() -> String {
    let loadavg = fs::read_to_string("/proc/loadavg")
        .map(|s| s.split_whitespace().take(3).collect::<Vec<_>>().join(", "))
        .unwrap_or_else(|_| "0.5, 0.4, 0.3".to_string());

    let (model, threads) = read_cpu_model_and_threads();
    format!(
        "CPU {} ({} luồng) đang hoạt động ổn định, mức tải trung bình là: {}.",
        model, threads, loadavg
    )
}

pub fn get_ram_info() -> String {
    let (mem_used_gb, mem_total_gb) = read_ram_usage_gb();
    format!(
        "Bộ nhớ RAM đang sử dụng {:.1} GB trên tổng số {:.1} GB.",
        mem_used_gb, mem_total_gb
    )
}

pub fn get_disk_info() -> String {
    match read_root_disk_gb() {
        Some((used_gb, avail_gb, total_gb, cap_pct)) => format!(
            "Ổ cứng gốc đang dùng {:.1} GB trên tổng số {:.1} GB ({} đã dùng), còn trống {:.1} GB.",
            used_gb, total_gb, cap_pct, avail_gb
        ),
        None => "Hiện không đọc được thông tin dung lượng ổ cứng.".to_string(),
    }
}

pub fn get_uptime_info() -> String {
    if let Ok(raw) = fs::read_to_string("/proc/uptime") {
        if let Some((d, h, m)) = parse_uptime_seconds(&raw) {
            return format!("Máy đã bật được {}.", format_uptime_vietnamese(d, h, m));
        }
    }
    "Hiện không đọc được thời gian bật máy.".to_string()
}

pub fn get_system_hardware_info() -> String {
    let os_name = read_os_pretty_name();
    let (cpu_raw, threads) = read_cpu_model_and_threads();
    let cpu_short = cpu_raw
        .split(" @ ")
        .next()
        .unwrap_or(&cpu_raw)
        .trim()
        .to_string();
    let (mem_used_gb, mem_total_gb) = read_ram_usage_gb();

    let mut summary = format!(
        "Cấu hình máy tính: Hệ điều hành {}. CPU {}, {} luồng. RAM đang dùng {:.1} GB trên {:.1} GB.",
        os_name, cpu_short, threads, mem_used_gb, mem_total_gb
    );

    if let Some((used_gb, avail_gb, total_gb, _)) = read_root_disk_gb() {
        summary.push_str(&format!(
            " Ổ cứng gốc dùng {:.1} GB trên {:.1} GB, còn trống {:.1} GB.",
            used_gb, total_gb, avail_gb
        ));
    }

    if let Some(gpu) = read_gpu_summary() {
        summary.push_str(&format!(" Đồ họa {}.", gpu));
    }

    if let Ok(raw) = fs::read_to_string("/proc/uptime") {
        if let Some((d, h, m)) = parse_uptime_seconds(&raw) {
            summary.push_str(&format!(
                " Đã bật máy được {}.",
                format_uptime_vietnamese(d, h, m)
            ));
        }
    }

    summary
}

pub fn get_network_speed_info() -> String {
    let output = Command::new("ping")
        .args(["-c", "1", "-W", "2", "8.8.8.8"])
        .output();

    if let Ok(out) = output {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            if let Some(idx) = text.find("time=") {
                let rest = &text[idx + 5..];
                let time_ms = rest.split_whitespace().next().unwrap_or("0");
                return format!("Độ trễ mạng Internet là {} mili giây, kết nối ổn định.", time_ms);
            }
            return "Kết nối mạng Internet đang hoạt động bình thường.".to_string();
        }
    }
    "Hiện tại không thể kết nối tới Internet. Bạn hãy kiểm tra lại Wi-Fi hoặc dây mạng nhé.".to_string()
}

pub fn get_system_volume_status() -> Option<(u32, bool)> {
    let out = Command::new("wpctl")
        .args(["get-volume", "@DEFAULT_AUDIO_SINK@"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout);
    let muted = s.contains("[MUTED]");
    for tok in s.split_whitespace() {
        if let Ok(val) = tok.parse::<f32>() {
            return Some(((val * 100.0).round().clamp(0.0, 150.0) as u32, muted));
        }
    }
    None
}

pub fn format_system_volume_status() -> String {
    match get_system_volume_status() {
        Some((pct, true)) => {
            format!("Âm lượng hiện tại đang ở mức {} phần trăm và đang tắt tiếng.", pct)
        }
        Some((pct, false)) => format!("Âm lượng hiện tại đang ở mức {} phần trăm.", pct),
        None => "Không đọc được mức âm lượng hệ thống lúc này.".to_string(),
    }
}

pub fn normalize_wpctl_delta(delta: &str) -> String {
    let trimmed = delta.trim();
    let is_down = trimmed.starts_with('-') || trimmed.ends_with('-');
    let digits: String = trimmed
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let num = if digits.is_empty() { "10" } else { digits.as_str() };
    let sign = if is_down { "-" } else { "+" };
    format!("{}%{}", num, sign)
}

pub fn set_system_mute(muted: bool) -> bool {
    let val = if muted { "1" } else { "0" };
    if Command::new("wpctl")
        .args(["set-mute", "@DEFAULT_AUDIO_SINK@", val])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        return true;
    }
    let amix_val = if muted { "mute" } else { "unmute" };
    Command::new("amixer")
        .args(["sset", "Master", amix_val])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn set_system_volume(percent: u32) -> bool {
    let clamped = percent.min(100);
    let pct_str = format!("{}%", clamped);
    let ok = Command::new("wpctl")
        .args(["set-volume", "-l", "1.0", "@DEFAULT_AUDIO_SINK@", &pct_str])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        if clamped > 0 {
            let _ = set_system_mute(false);
        }
        return true;
    }
    Command::new("amixer")
        .args(["sset", "Master", &pct_str])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn adjust_system_volume(delta: &str) -> bool {
    // wpctl đòi hỏi hậu tố dạng "10%+" hoặc "10%-" (tiền tố "+10%" / "-10%" bị báo lỗi cú pháp)
    let wpctl_arg = normalize_wpctl_delta(delta);
    let is_up = wpctl_arg.ends_with('+');
    let ok = Command::new("wpctl")
        .args(["set-volume", "-l", "1.0", "@DEFAULT_AUDIO_SINK@", &wpctl_arg])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        if is_up {
            let _ = set_system_mute(false);
        }
        return true;
    }
    let sign = if is_up { "+" } else { "-" };
    let num: String = wpctl_arg.chars().filter(|c| c.is_ascii_digit()).collect();
    let amix_arg = format!("{}%{}", if num.is_empty() { "10" } else { &num }, sign);
    Command::new("amixer")
        .args(["sset", "Master", &amix_arg])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn toggle_system_mute() -> bool {
    if Command::new("wpctl")
        .args(["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        return true;
    }
    Command::new("amixer")
        .args(["sset", "Master", "toggle"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn adjust_brightness(delta: &str) -> bool {
    if let Ok(out) = Command::new("brightnessctl").args(["set", delta]).output() {
        if out.status.success() {
            return true;
        }
    }

    // Fallback chuẩn trên Ubuntu GNOME qua SettingsDaemon D-Bus (không cần quyền nhóm video)
    let method = if delta.contains('-') {
        "org.gnome.SettingsDaemon.Power.Screen.StepDown"
    } else {
        "org.gnome.SettingsDaemon.Power.Screen.StepUp"
    };

    Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--dest",
            "org.gnome.SettingsDaemon.Power",
            "--object-path",
            "/org/gnome/SettingsDaemon/Power",
            "--method",
            method,
        ])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn set_wifi_state(enable: bool) {
    let arg = if enable { "on" } else { "off" };
    let _ = Command::new("nmcli")
        .args(["radio", "wifi", arg])
        .output();
}

pub fn set_bluetooth_state(enable: bool) {
    let arg = if enable { "on" } else { "off" };
    let _ = Command::new("bluetoothctl")
        .args(["power", arg])
        .output();
}

pub fn set_asus_profile(profile: &str) -> String {
    let (ppd_name, label, sysfs_code) = match profile {
        "Quiet" => ("power-saver", "Yên tĩnh tiết kiệm pin", "2"),
        "Performance" => ("performance", "Hiệu năng cao Turbo", "1"),
        _ => ("balanced", "Cân bằng mượt mà", "0"),
    };

    // 1. Chuẩn Ubuntu GNOME (không cần quyền root)
    if let Ok(out) = Command::new("powerprofilesctl")
        .args(["set", ppd_name])
        .output()
    {
        if out.status.success() {
            return format!("Đã chuyển sang chế độ {} cho bạn.", label);
        }
    }

    // 2. Nếu máy có cài asusctl
    if let Ok(out) = Command::new("asusctl")
        .args(["profile", "-P", profile])
        .output()
    {
        if out.status.success() {
            return format!("Đã chuyển sang chế độ {} qua asusctl.", label);
        }
    }

    // 3. Fallback ghi sysfs trực tiếp (chỉ chạy nếu có quyền udev/root)
    let sys_path = "/sys/devices/platform/asus-nb-wmi/throttle_thermal_policy";
    if fs::write(sys_path, sysfs_code).is_ok() {
        return format!("Đã chuyển sang chế độ {} cho bạn.", label);
    }

    "Không thể đổi chế độ hiệu năng. Bạn hãy kiểm tra dịch vụ power-profiles-daemon trên Ubuntu nhé.".to_string()
}

static PENDING_SLEEP_AFTER_REPLY: AtomicBool = AtomicBool::new(false);

pub fn request_lock_and_sleep() {
    PENDING_SLEEP_AFTER_REPLY.store(true, Ordering::SeqCst);
}

pub fn has_pending_sleep() -> bool {
    PENDING_SLEEP_AFTER_REPLY.load(Ordering::SeqCst)
}

pub fn cancel_pending_sleep() {
    PENDING_SLEEP_AFTER_REPLY.store(false, Ordering::SeqCst);
}

pub fn take_pending_sleep(interrupted: bool) -> bool {
    let was_pending = PENDING_SLEEP_AFTER_REPLY.swap(false, Ordering::SeqCst);
    was_pending && !interrupted
}

fn resolve_graphical_session_id() -> Option<String> {
    if let Ok(id) = std::env::var("XDG_SESSION_ID") {
        let trimmed = id.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }

    let user = std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .ok()?;
    let out = Command::new("loginctl")
        .args(["show-user", user.trim(), "-p", "Display", "--value"])
        .output()
        .ok()?;
    if out.status.success() {
        let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !id.is_empty() {
            return Some(id);
        }
    }
    None
}

pub fn lock_screen() {
    let mut locked = false;
    if let Some(session_id) = resolve_graphical_session_id() {
        locked = Command::new("loginctl")
            .args(["lock-session", &session_id])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
    }

    if !locked {
        locked = Command::new("gdbus")
            .args([
                "call",
                "--session",
                "--dest",
                "org.gnome.ScreenSaver",
                "--object-path",
                "/org/gnome/ScreenSaver",
                "--method",
                "org.gnome.ScreenSaver.Lock",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
    }

    if !locked {
        let _ = Command::new("loginctl")
            .arg("lock-sessions")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

pub fn suspend_system() -> bool {
    if Command::new("systemctl")
        .arg("suspend")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        return true;
    }

    if Command::new("loginctl")
        .arg("suspend")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        return true;
    }

    Command::new("gdbus")
        .args([
            "call",
            "--system",
            "--dest",
            "org.freedesktop.login1",
            "--object-path",
            "/org/freedesktop/login1",
            "--method",
            "org.freedesktop.login1.Manager.Suspend",
            "true",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Khóa màn hình trước rồi đưa máy tính vào chế độ ngủ (Suspend).
pub fn lock_and_sleep_now() {
    println!("😴 [Power]: Đang khóa màn hình và đưa máy vào chế độ ngủ (Sleep)...");
    lock_screen();
    std::thread::sleep(std::time::Duration::from_millis(400));
    if !suspend_system() {
        eprintln!("⚠️ [Power]: Không thể kích hoạt chế độ ngủ (systemctl/loginctl suspend).");
    }
}

pub fn take_screenshot(mode: &str) -> String {
    let dest = dirs::picture_dir()
        .map(|p| p.join("Screenshots"))
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join("Pictures/Screenshots"));
    let _ = fs::create_dir_all(&dest);
    let filename = format!("screenshot_{}.png", Local::now().format("%Y%m%d_%H%M%S"));
    let path = dest.join(filename);

    // 1. Hyprland / wlroots
    if is_hyprland() {
        let spawned = if mode == "region" {
            Command::new("sh")
                .arg("-c")
                .arg(format!("grim -g \"$(slurp)\" \"{}\"", path.display()))
                .spawn()
                .is_ok()
        } else {
            Command::new("grim").arg(&path).spawn().is_ok()
        };
        if spawned {
            return "Đã kích hoạt chụp ảnh màn hình cho bạn.".to_string();
        }
    }

    // 2. Ubuntu GNOME: ưu tiên gnome-screenshot nếu đã cài
    let mut gs = Command::new("gnome-screenshot");
    if mode == "region" {
        gs.arg("-a");
    }
    gs.arg("-f").arg(&path);
    if gs.stdout(Stdio::null()).stderr(Stdio::null()).spawn().is_ok() {
        return "Đã kích hoạt chụp ảnh màn hình và lưu vào thư mục Pictures/Screenshots.".to_string();
    }

    // 3. Fallback chuẩn Wayland mọi bản Ubuntu GNOME qua XDG Desktop Portal (không cần cài thêm app)
    let interactive = if mode == "region" { "true" } else { "false" };
    let options = format!("{{'interactive': <{}>}}", interactive);
    let portal_ok = Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--dest",
            "org.freedesktop.portal.Desktop",
            "--object-path",
            "/org/freedesktop/portal/desktop",
            "--method",
            "org.freedesktop.portal.Screenshot.Screenshot",
            "",
            &options,
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok();

    if portal_ok {
        return "Đã mở công cụ chụp ảnh màn hình của Ubuntu cho bạn.".to_string();
    }

    "Không tìm thấy công cụ chụp màn hình. Bạn có thể cài thêm gnome-screenshot nhé.".to_string()
}

#[derive(Default)]
struct AudioFocusState {
    paused_players: Vec<String>,
    muted_stream_ids: Vec<u32>,
    session_depth: usize,
    user_explicit_pause: bool,
}

static AUDIO_FOCUS_STATE: LazyLock<Mutex<AudioFocusState>> =
    LazyLock::new(|| Mutex::new(AudioFocusState::default()));

/// Tự động tạm dừng tất cả âm thanh/nhạc đang phát trên máy khi trợ lý kích hoạt,
/// và tự động phát lại đúng các nguồn đó khi hội thoại kết thúc.
pub struct AssistantAudioFocusGuard {
    active: bool,
}

impl AssistantAudioFocusGuard {
    pub fn acquire(enabled: bool) -> Self {
        if enabled {
            pause_all_audio_for_assistant();
        }
        Self { active: enabled }
    }
}

impl Drop for AssistantAudioFocusGuard {
    fn drop(&mut self) {
        if self.active {
            resume_audio_after_assistant();
        }
    }
}

fn collect_playing_mpris_players() -> Vec<String> {
    let mut playing = Vec::new();
    let Ok(list_out) = Command::new("playerctl").arg("-l").output() else {
        return playing;
    };
    if !list_out.status.success() {
        return playing;
    }
    for line in String::from_utf8_lossy(&list_out.stdout).lines() {
        let p = line.trim();
        if p.is_empty() {
            continue;
        }
        if let Ok(st) = Command::new("playerctl").args(["-p", p, "status"]).output() {
            if String::from_utf8_lossy(&st.stdout).trim().eq_ignore_ascii_case("playing") {
                playing.push(p.to_string());
            }
        }
    }
    playing
}

fn find_non_mpris_active_audio_streams(pw_json: &str, paused_players: &[String]) -> Vec<u32> {
    let Ok(serde_json::Value::Array(nodes)) = serde_json::from_str::<serde_json::Value>(pw_json)
    else {
        return Vec::new();
    };

    let player_prefixes: Vec<String> = paused_players
        .iter()
        .map(|p| p.split('.').next().unwrap_or(p).to_lowercase())
        .collect();

    let mut ids = Vec::new();
    for node in nodes {
        if node.get("type").and_then(|v| v.as_str()) != Some("PipeWire:Interface:Node") {
            continue;
        }
        let Some(info) = node.get("info") else {
            continue;
        };
        if info.get("state").and_then(|v| v.as_str()) != Some("running") {
            continue;
        }
        let Some(props) = info.get("props") else {
            continue;
        };
        if props.get("media.class").and_then(|v| v.as_str()) != Some("Stream/Output/Audio") {
            continue;
        }

        let props_param = info
            .get("params")
            .and_then(|p| p.get("Props"))
            .and_then(|p| p.as_array())
            .and_then(|arr| arr.first());
        let already_muted = props_param
            .and_then(|obj| obj.get("mute"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
            || props_param
                .and_then(|obj| obj.get("softMute"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
        if already_muted {
            continue;
        }

        let app_name = props
            .get("application.name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_lowercase();
        let node_name = props
            .get("node.name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_lowercase();
        let bin_name = props
            .get("application.process.binary")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_lowercase();
        let media_role = props
            .get("media.role")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_lowercase();

        let is_self_or_internal = media_role == "assistant"
            || media_role == "notification"
            || [
                "pw-cat",
                "piper",
                "espeak",
                "speech-dispatcher",
                "echo_cancel",
                "echo-cancel",
                "ai-assistant",
            ]
            .iter()
            .any(|kw| app_name.contains(kw) || node_name.contains(kw) || bin_name.contains(kw));
        if is_self_or_internal {
            continue;
        }

        let covered_by_mpris = player_prefixes.iter().any(|pref| {
            !pref.is_empty()
                && (app_name.contains(pref) || node_name.contains(pref) || bin_name.contains(pref))
        });
        if covered_by_mpris {
            continue;
        }

        if let Some(id) = node.get("id").and_then(|v| v.as_u64()) {
            ids.push(id as u32);
        }
    }
    ids
}

/// Tắt/bật tiếng tạm thời ở tầng PipeWire `softMute` cho đúng node đang phát,
/// tránh ghi đè trạng thái `mute: true` vĩnh viễn vào WirePlumber stream-properties.
fn set_stream_soft_mute(node_id: u32, muted: bool) {
    let pod = if muted {
        "{ softMute: true }"
    } else {
        "{ softMute: false }"
    };
    let ok = Command::new("pw-cli")
        .args(["set-param", &node_id.to_string(), "Props", pod])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    if !ok {
        let _ = Command::new("wpctl")
            .args(["set-mute", &node_id.to_string(), if muted { "1" } else { "0" }])
            .status();
    }
}

pub fn pause_all_audio_for_assistant() {
    let mut state = AUDIO_FOCUS_STATE.lock().unwrap();
    state.session_depth += 1;
    if state.session_depth > 1 {
        return;
    }

    state.paused_players.clear();
    state.muted_stream_ids.clear();
    state.user_explicit_pause = false;

    let playing = collect_playing_mpris_players();
    for p in &playing {
        let _ = Command::new("playerctl").args(["-p", p, "pause"]).status();
    }

    let mut non_mpris_ids = Vec::new();
    if let Ok(out) = Command::new("pw-dump").output() {
        if out.status.success() {
            let json_str = String::from_utf8_lossy(&out.stdout);
            non_mpris_ids = find_non_mpris_active_audio_streams(&json_str, &playing);
            for &id in &non_mpris_ids {
                set_stream_soft_mute(id, true);
            }
        }
    }

    if !playing.is_empty() || !non_mpris_ids.is_empty() {
        println!(
            "⏸️ [Audio Focus]: Đã tạm dừng {} trình phát MPRIS {:?} và {} luồng âm thanh nền.",
            playing.len(),
            playing,
            non_mpris_ids.len()
        );
    }

    state.paused_players = playing;
    state.muted_stream_ids = non_mpris_ids;
}

pub fn resume_audio_after_assistant() {
    let (players, stream_ids, skip_mpris_resume) = {
        let mut state = AUDIO_FOCUS_STATE.lock().unwrap();
        state.session_depth = state.session_depth.saturating_sub(1);
        if state.session_depth > 0 {
            return;
        }
        let players = std::mem::take(&mut state.paused_players);
        let stream_ids = std::mem::take(&mut state.muted_stream_ids);
        let skip = state.user_explicit_pause;
        state.user_explicit_pause = false;
        (players, stream_ids, skip)
    };

    for &id in &stream_ids {
        set_stream_soft_mute(id, false);
    }

    if !skip_mpris_resume {
        for p in &players {
            let _ = Command::new("playerctl").args(["-p", p, "play"]).status();
        }
        if !players.is_empty() || !stream_ids.is_empty() {
            println!(
                "▶️ [Audio Focus]: Đã tự động phát lại {} trình phát MPRIS {:?} và mở {} luồng nền.",
                players.len(),
                players,
                stream_ids.len()
            );
        }
    }
}

pub fn media_pause() {
    {
        let mut state = AUDIO_FOCUS_STATE.lock().unwrap();
        state.user_explicit_pause = true;
        state.paused_players.clear();
    }
    let _ = Command::new("playerctl").args(["-a", "pause"]).output();
}

pub fn media_play() {
    {
        let mut state = AUDIO_FOCUS_STATE.lock().unwrap();
        state.user_explicit_pause = false;
        state.paused_players.clear();
    }
    let _ = Command::new("playerctl").arg("play").output();
}

pub fn media_next() {
    let _ = Command::new("playerctl").arg("next").output();
}

pub fn media_previous() {
    let _ = Command::new("playerctl").arg("previous").output();
}

pub fn is_media_playing() -> bool {
    Command::new("playerctl")
        .args(["-a", "status"])
        .output()
        .map(|out| {
            let s = String::from_utf8_lossy(&out.stdout).to_lowercase();
            s.lines().any(|l| l.trim() == "playing")
        })
        .unwrap_or(false)
}

pub fn get_current_media_track() -> String {
    let out = Command::new("playerctl")
        .args(["metadata", "--format", "{{artist}} - {{title}}"])
        .output();

    if let Ok(o) = out {
        if o.status.success() {
            let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if !s.is_empty() {
                return format!("Bài hát đang phát là: {}.", s);
            }
        }
    }
    "Hiện tại máy không có bài hát nào đang phát qua trình đa phương tiện.".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_wpctl_delta() {
        assert_eq!(normalize_wpctl_delta("+10%"), "10%+");
        assert_eq!(normalize_wpctl_delta("-10%"), "10%-");
        assert_eq!(normalize_wpctl_delta("20%+"), "20%+");
        assert_eq!(normalize_wpctl_delta("15%-"), "15%-");
        assert_eq!(normalize_wpctl_delta("-5"), "5%-");
    }

    #[test]
    fn test_find_non_mpris_active_audio_streams_filters_properly() {
        let sample = r#"[
          {
            "id": 40,
            "type": "PipeWire:Interface:Node",
            "info": {
              "state": "running",
              "props": {
                "media.class": "Stream/Output/Audio",
                "node.name": "echo_cancel_playback"
              },
              "params": { "Props": [ { "mute": false } ] }
            }
          },
          {
            "id": 91,
            "type": "PipeWire:Interface:Node",
            "info": {
              "state": "running",
              "props": {
                "media.class": "Stream/Output/Audio",
                "application.name": "Spotify",
                "node.name": "spotify"
              },
              "params": { "Props": [ { "mute": false } ] }
            }
          },
          {
            "id": 92,
            "type": "PipeWire:Interface:Node",
            "info": {
              "state": "running",
              "props": {
                "media.class": "Stream/Output/Audio",
                "application.name": "Discord",
                "node.name": "WEBRTC VoiceEngine"
              },
              "params": { "Props": [ { "mute": false } ] }
            }
          },
          {
            "id": 93,
            "type": "PipeWire:Interface:Node",
            "info": {
              "state": "running",
              "props": {
                "media.class": "Stream/Output/Audio",
                "application.name": "pw-cat",
                "node.name": "pw-cat"
              },
              "params": { "Props": [ { "mute": false } ] }
            }
          },
          {
            "id": 94,
            "type": "PipeWire:Interface:Node",
            "info": {
              "state": "running",
              "props": {
                "media.class": "Stream/Output/Audio",
                "media.role": "Assistant",
                "application.name": "custom-tts"
              },
              "params": { "Props": [ { "mute": false, "softMute": false } ] }
            }
          },
          {
            "id": 95,
            "type": "PipeWire:Interface:Node",
            "info": {
              "state": "running",
              "props": {
                "media.class": "Stream/Output/Audio",
                "application.name": "VLC",
                "node.name": "vlc"
              },
              "params": { "Props": [ { "mute": false, "softMute": true } ] }
            }
          }
        ]"#;
        let ids = find_non_mpris_active_audio_streams(sample, &["spotify".to_string()]);
        assert_eq!(ids, vec![92]);
    }

    #[test]
    fn test_pending_sleep_flag_lifecycle() {
        cancel_pending_sleep();
        assert!(!has_pending_sleep());

        request_lock_and_sleep();
        assert!(has_pending_sleep());
        // Khi người dùng ngắt/stop giữa chừng thì hủy sleep
        assert!(!take_pending_sleep(true));
        assert!(!has_pending_sleep());

        request_lock_and_sleep();
        assert!(take_pending_sleep(false));
        assert!(!has_pending_sleep());
    }

    #[test]
    fn test_hardware_parsers_and_formatting() {
        let lspci_sample = "\
0000:00:02.0 VGA compatible controller: Intel Corporation TigerLake-H GT1 [UHD Graphics] (rev 01)\n\
0000:01:00.0 VGA compatible controller: NVIDIA Corporation GA107M [GeForce RTX 3050 Mobile] (rev a1)\n\
0000:00:14.0 USB controller: Intel Corporation Tiger Lake-H USB 3.2 Gen 2x1 xHCI Host Controller (rev 11)\n";
        let gpus = parse_gpu_lines(lspci_sample).expect("should parse VGA lines");
        assert_eq!(gpus, "Intel UHD Graphics và NVIDIA GeForce RTX 3050 Mobile");

        assert_eq!(parse_uptime_seconds("6610.12 62482.29\n"), Some((0, 1, 50)));
        assert_eq!(format_uptime_vietnamese(0, 1, 50), "1 giờ 50 phút");
        assert_eq!(format_uptime_vietnamese(2, 0, 5), "2 ngày 5 phút");
        assert_eq!(format_uptime_vietnamese(0, 0, 0), "dưới 1 phút");

        let hw = get_system_hardware_info();
        assert!(hw.contains("Hệ điều hành") && hw.contains("CPU") && hw.contains("RAM"));
        assert!(get_ram_info().contains("Bộ nhớ RAM"));
    }
}
