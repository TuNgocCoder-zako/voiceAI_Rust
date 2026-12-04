use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use tokio::sync::broadcast;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    Auto = 0,
    Light = 1,
    Dark = 2,
}

impl ThemeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ThemeMode::Auto => "auto",
            ThemeMode::Light => "light",
            ThemeMode::Dark => "dark",
        }
    }

    pub fn label_vi(self) -> &'static str {
        match self {
            ThemeMode::Auto => "tự động theo hệ thống",
            ThemeMode::Light => "sáng",
            ThemeMode::Dark => "tối",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Option<Self> {
        match raw.trim().to_lowercase().as_str() {
            "auto" | "system" | "tự động" | "tu dong" | "hệ thống" => Some(ThemeMode::Auto),
            "light" | "sáng" | "sang" => Some(ThemeMode::Light),
            "dark" | "tối" | "toi" => Some(ThemeMode::Dark),
            _ => None,
        }
    }

    pub fn next(self) -> Self {
        match self {
            ThemeMode::Auto => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
            ThemeMode::Dark => ThemeMode::Auto,
        }
    }
}

impl From<u8> for ThemeMode {
    fn from(v: u8) -> Self {
        match v {
            1 => ThemeMode::Light,
            2 => ThemeMode::Dark,
            _ => ThemeMode::Auto,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct UiPrefsFile {
    theme_mode: String,
    #[serde(default)]
    onboarding_completed: bool,
    #[serde(default)]
    always_listen_followup: bool,
}

fn ui_prefs_path() -> PathBuf {
    if let Ok(p) = std::env::var("AI_ASSISTANT_UI_PREFS") {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    dirs::data_local_dir()
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".local/share"))
        .join("voice-ai")
        .join("ui_prefs.json")
}

fn load_ui_prefs() -> UiPrefsFile {
    let path = ui_prefs_path();
    if let Ok(raw) = std::fs::read_to_string(&path) {
        if let Ok(prefs) = serde_json::from_str::<UiPrefsFile>(&raw) {
            return prefs;
        }
    }
    UiPrefsFile {
        theme_mode: "auto".to_string(),
        onboarding_completed: false,
        always_listen_followup: false,
    }
}

fn save_ui_prefs(mode: ThemeMode, onboarding_completed: bool, always_listen_followup: bool) {
    let path = ui_prefs_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let prefs = UiPrefsFile {
        theme_mode: mode.as_str().to_string(),
        onboarding_completed,
        always_listen_followup,
    };
    if let Ok(json) = serde_json::to_string_pretty(&prefs) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, &json).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        } else {
            let _ = std::fs::write(&path, json);
        }
    }
}

static GLOBAL_THEME_MODE: LazyLock<AtomicU8> = LazyLock::new(|| {
    let prefs = load_ui_prefs();
    let m = ThemeMode::from_str_lossy(&prefs.theme_mode).unwrap_or(ThemeMode::Auto);
    AtomicU8::new(m as u8)
});

static GLOBAL_ONBOARDING_DONE: LazyLock<AtomicBool> =
    LazyLock::new(|| AtomicBool::new(load_ui_prefs().onboarding_completed));

static GLOBAL_ALWAYS_LISTEN: LazyLock<AtomicBool> =
    LazyLock::new(|| AtomicBool::new(load_ui_prefs().always_listen_followup));

static OPEN_SETTINGS_REQ: AtomicBool = AtomicBool::new(false);

pub fn get_global_theme_mode() -> ThemeMode {
    ThemeMode::from(GLOBAL_THEME_MODE.load(Ordering::SeqCst))
}

pub fn is_onboarding_completed() -> bool {
    GLOBAL_ONBOARDING_DONE.load(Ordering::SeqCst)
}

pub fn set_onboarding_completed(done: bool) {
    GLOBAL_ONBOARDING_DONE.store(done, Ordering::SeqCst);
    save_ui_prefs(get_global_theme_mode(), done, is_always_listen_followup());
}

pub fn is_always_listen_followup() -> bool {
    GLOBAL_ALWAYS_LISTEN.load(Ordering::SeqCst)
}

pub fn set_always_listen_followup(enabled: bool) {
    GLOBAL_ALWAYS_LISTEN.store(enabled, Ordering::SeqCst);
    save_ui_prefs(get_global_theme_mode(), is_onboarding_completed(), enabled);
}

pub fn request_open_settings() {
    OPEN_SETTINGS_REQ.store(true, Ordering::SeqCst);
}

pub fn take_open_settings_request() -> bool {
    OPEN_SETTINGS_REQ.swap(false, Ordering::SeqCst)
}

pub fn detect_system_theme() -> &'static str {
    if let Ok(out) = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "color-scheme"])
        .output()
    {
        if out.status.success() {
            let val = String::from_utf8_lossy(&out.stdout).to_lowercase();
            if val.contains("prefer-dark") {
                return "dark";
            }
            if val.contains("prefer-light") {
                return "light";
            }
        }
    }
    if let Ok(out) = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "gtk-theme"])
        .output()
    {
        if out.status.success() {
            let val = String::from_utf8_lossy(&out.stdout).to_lowercase();
            if val.contains("-dark") {
                return "dark";
            }
            if !val.trim().is_empty() {
                return "light";
            }
        }
    }
    if let Ok(gtk_theme) = std::env::var("GTK_THEME") {
        if gtk_theme.to_lowercase().contains("dark") {
            return "dark";
        }
    }
    "dark"
}

pub fn resolve_effective_theme(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::Light => "light",
        ThemeMode::Dark => "dark",
        ThemeMode::Auto => detect_system_theme(),
    }
}

pub fn set_global_theme_mode(mode: ThemeMode) -> &'static str {
    GLOBAL_THEME_MODE.store(mode as u8, Ordering::SeqCst);
    save_ui_prefs(mode, is_onboarding_completed(), is_always_listen_followup());
    resolve_effective_theme(mode)
}

pub fn cycle_global_theme_mode() -> (ThemeMode, &'static str) {
    let next = get_global_theme_mode().next();
    let eff = set_global_theme_mode(next);
    (next, eff)
}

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

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UiVoiceOption {
    pub id: String,
    pub name: String,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SystemCheckSummary {
    pub mic_ok: bool,
    pub tts_ok: bool,
    pub ollama_ok: bool,
    pub ollama_model: String,
    pub whisper_gpu: bool,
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
    #[serde(default = "default_theme_mode_str")]
    pub theme_mode: String,
    #[serde(default = "default_theme_str")]
    pub theme: String,
    #[serde(default)]
    pub onboarding_completed: bool,
    #[serde(default)]
    pub always_listen_followup: bool,
    #[serde(default)]
    pub voice_id: String,
    #[serde(default)]
    pub voice_speed: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub voices: Vec<UiVoiceOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<SystemCheckSummary>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub system_prompt: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub system_prompt_path: String,
}

fn default_theme_mode_str() -> String {
    "auto".to_string()
}

fn default_theme_str() -> String {
    "dark".to_string()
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

    fn build_ui_state(
        &self,
        status: String,
        text: String,
        subtext: String,
        query: String,
        is_long_text: bool,
        long_answer: String,
        enroll_step: u8,
        enroll_total: u8,
    ) -> AlexaUiState {
        let now_sec = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        let theme_mode = get_global_theme_mode();
        let (voice_prof, voice_speed) = crate::speech::tts::active_profile_and_speed();
        AlexaUiState {
            status,
            text,
            subtext,
            query,
            is_long_text,
            long_answer,
            updated_at: now_sec,
            enroll_step,
            enroll_total,
            owner_enrolled: self.owner_enrolled.load(Ordering::SeqCst),
            theme_mode: theme_mode.as_str().to_string(),
            theme: resolve_effective_theme(theme_mode).to_string(),
            onboarding_completed: is_onboarding_completed(),
            always_listen_followup: is_always_listen_followup(),
            voice_id: voice_prof.id.to_string(),
            voice_speed,
            voices: Vec::new(),
            checks: None,
            system_prompt: String::new(),
            system_prompt_path: String::new(),
        }
    }

    pub async fn set_state_detailed(
        &self,
        new_state: AssistantState,
        text: Option<String>,
        subtext: Option<String>,
        query: Option<String>,
    ) {
        self.current_state.store(new_state as u8, Ordering::SeqCst);

        let t = text.clone().unwrap_or_default();
        let sub = subtext.unwrap_or_default();
        let q = query.unwrap_or_default();
        let is_long =
            new_state != AssistantState::Enrolling && (t.chars().count() > 52 || t.contains('\n'));
        let (enroll_step, enroll_total) = if new_state == AssistantState::Enrolling {
            *self.enroll_progress.lock().unwrap()
        } else {
            (0, 0)
        };

        let ui_state = self.build_ui_state(
            new_state.to_string(),
            t.clone(),
            sub,
            q,
            is_long,
            if is_long { t.clone() } else { String::new() },
            enroll_step,
            enroll_total,
        );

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
        let ui_state = self.build_ui_state(
            "chat".to_string(),
            "Nhập câu hỏi hoặc câu lệnh của bạn...".to_string(),
            String::new(),
            String::new(),
            false,
            String::new(),
            0,
            0,
        );

        write_ui_state_atomic(&ui_state);
    }

    /// Kích hoạt bảng Tinh chỉnh / Thiết lập ban đầu (Onboarding hoặc Settings) trên Overlay
    pub fn trigger_settings(
        &self,
        onboarding: bool,
        checks: SystemCheckSummary,
        voices: Vec<UiVoiceOption>,
    ) {
        let mut ui_state = self.build_ui_state(
            if onboarding {
                "onboarding".to_string()
            } else {
                "settings".to_string()
            },
            if onboarding {
                "Thiết lập Voice AI lần đầu".to_string()
            } else {
                "Tinh chỉnh giao diện & giọng nói".to_string()
            },
            String::new(),
            String::new(),
            false,
            String::new(),
            0,
            0,
        );
        ui_state.voices = voices;
        ui_state.checks = Some(checks);
        ui_state.system_prompt = crate::ai::ollama::load_effective_system_prompt();
        ui_state.system_prompt_path = crate::ai::ollama::system_prompt_path()
            .to_string_lossy()
            .into_owned();
        write_ui_state_atomic(&ui_state);
    }

    /// Khôi phục trạng thái UI về idle sau khi đã kích hoạt chat hoặc cài đặt
    pub fn reset_chat_to_idle(&self) {
        let ui_state = self.build_ui_state(
            "idle".to_string(),
            String::new(),
            String::new(),
            String::new(),
            false,
            String::new(),
            0,
            0,
        );

        write_ui_state_atomic(&ui_state);
    }

    pub fn theme_mode(&self) -> ThemeMode {
        get_global_theme_mode()
    }

    pub fn effective_theme(&self) -> &'static str {
        resolve_effective_theme(self.theme_mode())
    }

    pub async fn set_theme_mode(&self, mode: ThemeMode) -> &'static str {
        let eff = set_global_theme_mode(mode);
        let st = self.get_state_sync();
        self.set_state_detailed(st, None, None, None).await;
        eff
    }

    pub async fn cycle_theme_mode(&self) -> (ThemeMode, &'static str) {
        let next = self.theme_mode().next();
        let eff = self.set_theme_mode(next).await;
        (next, eff)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_theme_mode_parsing_and_cycle() {
        assert_eq!(ThemeMode::from_str_lossy("light"), Some(ThemeMode::Light));
        assert_eq!(ThemeMode::from_str_lossy("SÁNG"), Some(ThemeMode::Light));
        assert_eq!(ThemeMode::from_str_lossy("dark"), Some(ThemeMode::Dark));
        assert_eq!(ThemeMode::from_str_lossy("tối"), Some(ThemeMode::Dark));
        assert_eq!(ThemeMode::from_str_lossy("auto"), Some(ThemeMode::Auto));
        assert_eq!(ThemeMode::from_str_lossy("tự động"), Some(ThemeMode::Auto));
        assert_eq!(ThemeMode::from_str_lossy("unknown"), None);

        assert_eq!(ThemeMode::Auto.next(), ThemeMode::Light);
        assert_eq!(ThemeMode::Light.next(), ThemeMode::Dark);
        assert_eq!(ThemeMode::Dark.next(), ThemeMode::Auto);
        assert_eq!(resolve_effective_theme(ThemeMode::Light), "light");
        assert_eq!(resolve_effective_theme(ThemeMode::Dark), "dark");
    }
}
