use crate::core::state::{AssistantState, StateManager};
use crate::speech::{play_chime, ChimeType, PiperTts};
use chrono::{DateTime, Local, Timelike};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimerItem {
    pub id: usize,
    pub label: String,
    pub total_seconds: u64,
    #[serde(skip)]
    pub start_instant: Option<Instant>,
    #[serde(skip)]
    pub fire_at: Option<DateTime<Local>>,
}

#[derive(Clone, Default)]
pub struct TimerManager {
    timers: Arc<Mutex<Vec<TimerItem>>>,
    next_id: Arc<Mutex<usize>>,
}

impl TimerManager {
    pub fn new() -> Self {
        Self {
            timers: Arc::new(Mutex::new(Vec::new())),
            next_id: Arc::new(Mutex::new(1)),
        }
    }

    pub fn add_timer(&self, minutes: f64, label: &str) -> String {
        let total_secs = (minutes * 60.0).round().max(1.0) as u64;
        let mut id_lock = self.next_id.lock().unwrap();
        let id = *id_lock;
        *id_lock += 1;

        let now = Local::now();
        let fire_at = now + chrono::Duration::seconds(total_secs as i64);
        let clean_label = label.trim();
        let is_alarm_kind = clean_label.eq_ignore_ascii_case("báo thức");
        let item_label = if clean_label.is_empty() {
            "Hẹn giờ".to_string()
        } else {
            clean_label.to_string()
        };

        let item = TimerItem {
            id,
            label: item_label,
            total_seconds: total_secs,
            start_instant: Some(Instant::now()),
            fire_at: Some(fire_at),
        };

        let mut timers = self.timers.lock().unwrap();
        timers.push(item);

        let mins = total_secs / 60;
        let secs = total_secs % 60;
        let display_time = match (mins, secs) {
            (0, s) => format!("{} giây", s),
            (m, 0) => format!("{} phút", m),
            (m, s) => format!("{} phút {} giây", m, s),
        };
        let fire_clock = format!("{} giờ {:02} phút", fire_at.hour(), fire_at.minute());

        if clean_label.is_empty() {
            format!("Đã đặt hẹn giờ {} cho bạn (sẽ kêu lúc {}).", display_time, fire_clock)
        } else if is_alarm_kind {
            format!("Đã đặt báo thức sau {} cho bạn (sẽ kêu lúc {}).", display_time, fire_clock)
        } else {
            format!(
                "Đã đặt hẹn giờ {} cho '{}' (sẽ kêu lúc {}).",
                display_time, clean_label, fire_clock
            )
        }
    }

    pub fn add_alarm(&self, hour: u32, minute: u32, label: &str) -> String {
        let now = Local::now();
        let current_h = now.hour();
        let current_m = now.minute();

        let mut diff_min =
            (hour as i32 - current_h as i32) * 60 + (minute as i32 - current_m as i32);
        if diff_min <= 0 {
            diff_min += 24 * 60; // Ngày hôm sau
        }

        let default_label = format!("Báo thức {} giờ {:02} phút", hour, minute);
        let lbl = if label.is_empty() {
            &default_label
        } else {
            label
        };

        self.add_timer(diff_min as f64, lbl);

        format!("Đã cài báo thức lúc {} giờ {:02} phút cho bạn.", hour, minute)
    }

    pub fn cancel_all(&self) -> String {
        let mut timers = self.timers.lock().unwrap();
        let count = timers.len();
        timers.clear();
        if count == 0 {
            "Hiện tại bạn không có hẹn giờ hoặc báo thức nào đang chạy.".to_string()
        } else {
            format!("Đã hủy toàn bộ {} bộ hẹn giờ và báo thức cho bạn.", count)
        }
    }

    fn collect_active_reports(&self) -> Vec<String> {
        let timers = self.timers.lock().unwrap();
        let mut reports = Vec::new();
        for t in timers.iter() {
            if let Some(start) = t.start_instant {
                let elapsed = start.elapsed().as_secs();
                let clock_note = t
                    .fire_at
                    .map(|dt| format!(" lúc {} giờ {:02} phút", dt.hour(), dt.minute()))
                    .unwrap_or_default();
                if elapsed >= t.total_seconds {
                    reports.push(format!("'{}' đã tới giờ!", t.label));
                } else {
                    let remain = t.total_seconds - elapsed;
                    let m = remain / 60;
                    let s = remain % 60;
                    let remain_str = if m > 0 {
                        format!("còn {} phút {} giây", m, s)
                    } else {
                        format!("còn {} giây", s)
                    };
                    reports.push(format!("'{}' {} (sẽ kêu{})", t.label, remain_str, clock_note));
                }
            }
        }
        reports
    }

    pub fn check_timers(&self) -> String {
        let reports = self.collect_active_reports();
        if reports.is_empty() {
            "Hiện tại bạn không có hẹn giờ hoặc báo thức nào đang đếm ngược.".to_string()
        } else {
            reports.join("; ")
        }
    }

    /// Chuỗi tóm tắt ngắn cho System Prompt LLM để tránh LLM tự cộng sai thời gian báo thức/hẹn giờ.
    pub fn active_system_context(&self) -> String {
        let reports = self.collect_active_reports();
        if reports.is_empty() {
            String::new()
        } else {
            format!("\n- Hẹn giờ / Báo thức đang chạy: {}", reports.join("; "))
        }
    }

    /// Lấy và xóa toàn bộ các bộ hẹn giờ đã hết thời gian
    pub fn pop_expired(&self) -> Vec<TimerItem> {
        let mut timers = self.timers.lock().unwrap();
        let mut expired = Vec::new();
        let mut active = Vec::with_capacity(timers.len());

        for item in timers.drain(..) {
            let is_done = item
                .start_instant
                .map(|s| s.elapsed().as_secs() >= item.total_seconds)
                .unwrap_or(false);
            if is_done {
                expired.push(item);
            } else {
                active.push(item);
            }
        }

        *timers = active;
        expired
    }

    /// Tác vụ nền kiểm tra mỗi giây để tự động đổ chuông và đọc thông báo khi hết giờ
    pub fn spawn_watcher(&'static self, tts: Arc<PiperTts>, state_mgr: StateManager) {
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(1));
            loop {
                ticker.tick().await;
                let expired = self.pop_expired();
                for item in expired {
                    let trimmed_label = item.label.trim();
                    let label_lower = trimmed_label.to_lowercase();
                    let msg = if label_lower == "báo thức" {
                        "Đã đến giờ báo thức rồi bạn ơi!".to_string()
                    } else if label_lower.contains("báo thức") {
                        format!("Đã đến giờ {} rồi bạn ơi!", trimmed_label)
                    } else {
                        format!(
                            "Hết giờ rồi bạn ơi! '{}' đã hoàn thành.",
                            item.label
                        )
                    };
                    println!("⏰ [Timer]: {}", msg);

                    state_mgr
                        .set_state_full(
                            AssistantState::Speaking,
                            Some(msg.clone()),
                            Some(item.label.clone()),
                        )
                        .await;

                    let tts_clone = tts.clone();
                    let mgr_clone = state_mgr.clone();
                    let msg_clone = msg.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        play_chime(ChimeType::Success);
                        std::thread::sleep(Duration::from_millis(120));
                        play_chime(ChimeType::Success);
                        if tts_clone.is_available() {
                            tts_clone.speak(&msg_clone, Some(&mgr_clone));
                        }
                    })
                    .await;

                    state_mgr.set_state(AssistantState::Idle, None).await;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_timer_pop_expired() {
        let mgr = TimerManager::new();
        assert!(mgr.active_system_context().is_empty());

        let msg = mgr.add_timer(1.0 / 60.0, "Luộc trứng");
        assert!(msg.contains("1 giây"));
        assert!(!mgr.active_system_context().is_empty());
        assert!(mgr.pop_expired().is_empty());

        std::thread::sleep(Duration::from_millis(1050));
        let done = mgr.pop_expired();
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].label, "Luộc trứng");
        assert!(mgr.pop_expired().is_empty());
        assert!(mgr.active_system_context().is_empty());
    }

    #[test]
    fn test_alarm_clock_formatting_and_context() {
        let mgr = TimerManager::new();
        let alarm_msg = mgr.add_timer(5.0, "Báo thức");
        let alarm_lower = alarm_msg.to_lowercase();
        assert!(alarm_lower.contains("báo thức"), "unexpected: {alarm_msg}");
        assert!(alarm_msg.contains("sẽ kêu lúc"), "unexpected: {alarm_msg}");

        let check_msg = mgr.check_timers();
        assert!(check_msg.contains("còn"), "unexpected: {check_msg}");
        assert!(check_msg.contains("lúc"), "unexpected: {check_msg}");

        let ctx = mgr.active_system_context();
        assert!(!ctx.is_empty());
        assert!(ctx.to_lowercase().contains("báo thức"), "unexpected: {ctx}");
    }
}
