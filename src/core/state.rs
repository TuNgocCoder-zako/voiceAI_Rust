use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssistantState {
    Idle = 0,
    Listening = 1,
    Thinking = 2,
    Speaking = 3,
    Disabled = 4,
    Enrolling = 5,
}

impl From<u8> for AssistantState {
    fn from(v: u8) -> Self {
        match v {
            1 => AssistantState::Listening,
            2 => AssistantState::Thinking,
            3 => AssistantState::Speaking,
            4 => AssistantState::Disabled,
            5 => AssistantState::Enrolling,
            _ => AssistantState::Idle,
        }
    }
}

impl std::fmt::Display for AssistantState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AssistantState::Idle => write!(f, "idle"),
            AssistantState::Listening => write!(f, "listening"),
            AssistantState::Thinking => write!(f, "thinking"),
            AssistantState::Speaking => write!(f, "speaking"),
            AssistantState::Disabled => write!(f, "disabled"),
            AssistantState::Enrolling => write!(f, "enrolling"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateEvent {
    pub state: AssistantState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visual: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlexaUiState {
    pub status: String,
    pub text: String,
    pub subtext: String,
    pub query: String,
    pub is_long_text: bool,
    pub long_answer: String,
    pub updated_at: f64,
    #[serde(default)]
    pub enroll_step: u8,
    #[serde(default)]
    pub enroll_total: u8,
    #[serde(default)]
    pub owner_enrolled: bool,
}

static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn write_ui_state_atomic(state: &AlexaUiState) {
    if let Ok(json_str) = serde_json::to_string(state) {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let targets = [
            std::env::var("XDG_RUNTIME_DIR")
                .map(|d| format!("{}/alexa_state.json", d))
                .unwrap_or_else(|_| "/tmp/alexa_state.json".to_string()),
            "/tmp/alexa_state.json".to_string(),
        ];

        for path in targets {
            let tmp_path = format!("{}.tmp.{}.{}", path, std::process::id(), seq);
            if std::fs::write(&tmp_path, &json_str).is_ok() {
                let _ = std::fs::rename(&tmp_path, &path);
            }
        }
    }
}

#[derive(Clone)]
pub struct StateManager {
    current_state: Arc<AtomicU8>,
    broadcaster: broadcast::Sender<StateEvent>,
    is_interrupted: Arc<AtomicBool>,
    manual_trigger: Arc<AtomicBool>,
    enroll_trigger: Arc<AtomicBool>,
    owner_enrolled: Arc<AtomicBool>,
    enroll_progress: Arc<Mutex<(u8, u8)>>,
    generation: Arc<AtomicU64>,
}

impl StateManager {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(128);
        Self {
            current_state: Arc::new(AtomicU8::new(AssistantState::Idle as u8)),
            broadcaster: tx,
            is_interrupted: Arc::new(AtomicBool::new(false)),
            manual_trigger: Arc::new(AtomicBool::new(false)),
            enroll_trigger: Arc::new(AtomicBool::new(false)),
            owner_enrolled: Arc::new(AtomicBool::new(false)),
            enroll_progress: Arc::new(Mutex::new((0, 0))),
            generation: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn current_generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    pub fn bump_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::SeqCst).saturating_add(1)
    }

    pub fn set_owner_enrolled(&self, enrolled: bool) {
        self.owner_enrolled.store(enrolled, Ordering::SeqCst);
    }

    pub fn is_owner_enrolled(&self) -> bool {
        self.owner_enrolled.load(Ordering::SeqCst)
    }

    pub fn get_state_sync(&self) -> AssistantState {
        AssistantState::from(self.current_state.load(Ordering::SeqCst))
    }

    pub async fn get_state(&self) -> AssistantState {
        self.get_state_sync()
    }

    pub async fn set_state_full(
        &self,
        new_state: AssistantState,
        text: Option<String>,
        query: Option<String>,
    ) {
        self.set_state_detailed(new_state, text, None, query).await;
    }

    pub async fn set_state_detailed(
        &self,
        new_state: AssistantState,
        text: Option<String>,
        subtext: Option<String>,
        query: Option<String>,
    ) {
        self.current_state.store(new_state as u8, Ordering::SeqCst);

        let now_sec = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);

        let t = text.clone().unwrap_or_default();
        let sub = subtext.unwrap_or_default();
        let q = query.unwrap_or_default();
        let is_long = new_state != AssistantState::Enrolling && (t.chars().count() > 52 || t.contains('\n'));
        let (enroll_step, enroll_total) = if new_state == AssistantState::Enrolling {
            *self.enroll_progress.lock().unwrap()
        } else {
            (0, 0)
        };

        let ui_state = AlexaUiState {
            status: new_state.to_string(),
            text: t.clone(),
            subtext: sub,
            query: q,
            is_long_text: is_long,
            long_answer: if is_long { t.clone() } else { String::new() },
            updated_at: now_sec,
            enroll_step,
            enroll_total,
            owner_enrolled: self.owner_enrolled.load(Ordering::SeqCst),
        };

        write_ui_state_atomic(&ui_state);

        let event = StateEvent {
            state: new_state,
            text,
            visual: None,
        };
        let _ = self.broadcaster.send(event);
    }

    pub async fn set_enroll_state(&self, step: u8, total: u8, text: &str, subtext: &str) {
        {
            let mut guard = self.enroll_progress.lock().unwrap();
            *guard = (step, total);
        }
        self.set_state_detailed(
            AssistantState::Enrolling,
            Some(text.to_string()),
            Some(subtext.to_string()),
            None,
        )
        .await;
    }

    pub async fn set_state(&self, new_state: AssistantState, text: Option<String>) {
        self.set_state_full(new_state, text, None).await;
    }

    pub fn subscribe(&self) -> broadcast::Receiver<StateEvent> {
        self.broadcaster.subscribe()
    }

    pub fn interrupt(&self) {
        self.is_interrupted.store(true, Ordering::SeqCst);
    }

    pub fn reset_interrupt(&self) {
        self.is_interrupted.store(false, Ordering::SeqCst);
    }

    pub fn is_interrupted(&self) -> bool {
        self.is_interrupted.load(Ordering::SeqCst)
    }

    /// Đánh thức luồng thu âm ngay lập tức (dùng cho --trigger, --relisten và Voice Barge-in)
    pub fn trigger_listen(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.manual_trigger.store(true, Ordering::SeqCst);
        self.is_interrupted.store(true, Ordering::SeqCst);
    }

    /// Dừng mọi tác vụ đang nói / đang thu mà không mở lại mic
    pub fn stop_all(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.manual_trigger.store(false, Ordering::SeqCst);
        self.enroll_trigger.store(false, Ordering::SeqCst);
        self.is_interrupted.store(true, Ordering::SeqCst);
    }

    /// Yêu cầu bắt đầu quy trình đăng ký giọng nói chủ nhân (5 lần gọi Alexa)
    pub fn request_enroll(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.manual_trigger.store(false, Ordering::SeqCst);
        self.enroll_trigger.store(true, Ordering::SeqCst);
        self.is_interrupted.store(true, Ordering::SeqCst);
    }

    pub fn has_enroll_trigger(&self) -> bool {
        self.enroll_trigger.load(Ordering::SeqCst)
    }

    pub fn take_enroll_trigger(&self) -> bool {
        self.enroll_trigger.swap(false, Ordering::SeqCst)
    }

    /// Kích hoạt chế độ nhập văn bản trực tiếp trên Dynamic Island Overlay
    pub fn trigger_chat(&self) {
        let now_sec = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);

        let ui_state = AlexaUiState {
            status: "chat".to_string(),
            text: "Nhập câu hỏi hoặc câu lệnh của bạn...".to_string(),
            subtext: String::new(),
            query: String::new(),
            is_long_text: false,
            long_answer: String::new(),
            updated_at: now_sec,
            enroll_step: 0,
            enroll_total: 0,
            owner_enrolled: self.owner_enrolled.load(Ordering::SeqCst),
        };

        write_ui_state_atomic(&ui_state);
    }

    /// Khôi phục trạng thái UI về idle sau khi đã kích hoạt chat
    pub fn reset_chat_to_idle(&self) {
        let now_sec = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);

        let ui_state = AlexaUiState {
            status: "idle".to_string(),
            text: String::new(),
            subtext: String::new(),
            query: String::new(),
            is_long_text: false,
            long_answer: String::new(),
            updated_at: now_sec,
            enroll_step: 0,
            enroll_total: 0,
            owner_enrolled: self.owner_enrolled.load(Ordering::SeqCst),
        };

        write_ui_state_atomic(&ui_state);
    }

    pub fn has_manual_trigger(&self) -> bool {
        self.manual_trigger.load(Ordering::SeqCst)
    }

    pub fn take_manual_trigger(&self) -> bool {
        self.manual_trigger.swap(false, Ordering::SeqCst)
    }
}

impl Default for StateManager {
    fn default() -> Self {
        Self::new()
    }
}
