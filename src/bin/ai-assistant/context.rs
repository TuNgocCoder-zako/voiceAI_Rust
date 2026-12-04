use clap::{Parser, Subcommand};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use voice_ai::ai::{ModelRouter, OllamaClient};
use voice_ai::audio::{AudioRecorder, OwnerVoiceManager, SharedOwnerVoice, WhisperEngine};
use voice_ai::config::Config;
use voice_ai::core::memory::ConversationHistory;
use voice_ai::core::state::StateManager;
use voice_ai::speech::PiperTts;
use voice_ai::tools::apps::{build_app_index, DesktopApp};

#[derive(Subcommand, Debug, Clone)]
pub enum CliCommand {
    /// Đăng ký / xác minh giọng nói chủ nhân (5 lần gọi 'Alexa')
    #[command(alias = "verify", alias = "auth")]
    Enroll,
    /// Xem trạng thái hồ sơ giọng chủ nhân
    VoiceStatus,
    /// Xóa hồ sơ giọng chủ nhân đã lưu
    ResetVoice,
    /// Kiểm tra trạng thái trợ lý đang chạy nền
    Status,
}

#[derive(Parser, Debug)]
#[command(name = "ai-assistant")]
#[command(author = "TuNgocCoder <tudm.dev@gmail.com>")]
#[command(version = "3.5.0")]
#[command(about = "High-Performance Local Voice AI Assistant Daemon for Ubuntu (Rust)")]
pub struct Args {
    #[command(subcommand)]
    pub command: Option<CliCommand>,
    #[arg(short, long, help = "Chế độ bấm Enter để nhập lệnh văn bản (Push-to-Talk)")]
    pub push_to_talk: bool,

    #[arg(short, long, help = "Bật giọng nói phản hồi (Piper TTS offline)")]
    pub voice: bool,

    #[arg(short = 'l', long, help = "Chế độ nghe qua Microphone liên tục (Always-on VAD Chat)")]
    pub listen: bool,

    #[arg(short = 'w', long, help = "Chế độ đánh thức bằng từ khóa Wake Word rảnh tay")]
    pub wake_word: bool,

    #[arg(short = 'm', long, help = "Chỉ định thủ công mô hình LLM (Bỏ qua tự động định tuyến)")]
    pub model: Option<String>,

    #[arg(long, help = "Ép dùng mô hình suy luận sâu (Reasoning) khi dùng --query")]
    pub deep: bool,

    #[arg(long, help = "Gửi tín hiệu đánh thức tới trợ lý đang chạy nền")]
    pub trigger: bool,

    #[arg(long, help = "Gửi tín hiệu ngắt lời / dừng phát âm tới trợ lý đang chạy nền")]
    pub stop: bool,

    #[arg(long, help = "Dừng ngay và kích hoạt micro lắng nghe ngay lượt mới")]
    pub relisten: bool,

    #[arg(long, help = "Kiểm tra trạng thái của trợ lý đang chạy nền qua IPC")]
    pub status: bool,

    #[arg(long, help = "Chạy câu lệnh đơn lẻ rồi thoát ngay")]
    pub query: Option<String>,

    #[arg(long, help = "Đọc trực tiếp một đoạn văn bản qua TTS mà không gửi lên LLM")]
    pub speak: Option<String>,

    #[arg(long, help = "Chạy đo kiểm hiệu năng Fast-Path NLU siêu tốc")]
    pub benchmark: bool,

    #[arg(long, help = "Hiển thị trực tiếp điểm Silero VAD & openWakeWord theo thời gian thực")]
    pub debug_audio: bool,

    #[arg(long, help = "Mở giao diện gõ văn bản trực tiếp (Text Mode / Chat) trên Overlay")]
    pub chat: bool,

    #[arg(long, help = "Chuyển tiêu điểm bàn phím X11 tới cửa sổ Overlay")]
    pub focus: bool,

    #[arg(long, help = "Chế độ yên lặng khi truy vấn --query (không phát âm TTS)")]
    pub silent: bool,

    #[arg(long, help = "Đăng ký giọng nói chủ nhân qua 5 lần gọi 'Alexa'")]
    pub enroll: bool,

    #[arg(long, help = "Xóa hồ sơ giọng nói chủ nhân đã lưu")]
    pub reset_voice_profile: bool,

    #[arg(long, help = "Xem trạng thái hồ sơ giọng nói chủ nhân")]
    pub voice_status: bool,

    #[arg(long, help = "Kiểm tra độ khớp một file WAV 16kHz với hồ sơ giọng chủ nhân")]
    pub verify_wav: Option<std::path::PathBuf>,

    #[arg(long, value_name = "MODE", help = "Đặt giao diện sáng/tối cho Overlay (auto | light | dark | toggle | status)")]
    pub theme: Option<String>,

    #[arg(long, help = "Mở bảng Tinh chỉnh / Cài đặt giao diện & giọng nói trên Overlay")]
    pub settings: bool,

    #[arg(long, help = "Mở luồng Thiết lập lần đầu (Onboarding Wizard) trên Overlay")]
    pub onboarding: bool,

    #[arg(long, hide = true, help = "Đánh dấu đã hoàn tất thiết lập lần đầu")]
    pub complete_onboarding: bool,

    #[arg(long, value_name = "VOICE", help = "Chọn giọng đọc Piper TTS (vd: ngoc_lan, minh_anh, quang_huy, yen_nhi, thanh_nien)")]
    pub set_voice: Option<String>,

    #[arg(long, value_name = "SPEED", help = "Đặt tốc độ đọc Piper TTS (0.75 đến 1.50)")]
    pub set_speed: Option<f32>,

    #[arg(long, value_name = "PROMPT", help = "Lưu System Prompt tùy chỉnh cho trợ lý vào system_prompt.txt")]
    pub set_system_prompt: Option<String>,

    #[arg(long, help = "Khôi phục System Prompt về mặc định")]
    pub reset_system_prompt: bool,

    #[arg(long, value_name = "MODE", help = "Bật/tắt chế độ giữ mic nghe liên tục khi im lặng (on | off | toggle | status)")]
    pub always_listen: Option<String>,
}

#[derive(Clone)]
pub struct AppContext {
    pub config: Config,
    pub app_index: Arc<HashMap<String, DesktopApp>>,
    pub tts: Arc<PiperTts>,
    pub recorder: Arc<AudioRecorder>,
    pub whisper: Arc<WhisperEngine>,
    pub owner_voice: SharedOwnerVoice,
    pub ollama: Arc<OllamaClient>,
    pub model_router: Arc<ModelRouter>,
    pub history: Arc<Mutex<ConversationHistory>>,
    pub state_manager: StateManager,
    pub model_override: Option<String>,
}

impl AppContext {
    pub fn new(config: Config, model_override: Option<String>) -> Self {
        let ollama = Arc::new(OllamaClient::new(&config.ollama_url, &config.model));
        let model_router = Arc::new(ModelRouter::new(&config.ollama_url));
        let app_index = Arc::new(build_app_index());
        let whisper = Arc::new(WhisperEngine::new());
        let app_hints: Vec<String> = app_index.values().map(|a| a.name.clone()).collect();
        whisper.set_context_hints(&app_hints);
        let mut mgr = OwnerVoiceManager::load_default();
        let enrolled = mgr.is_enrolled_active();
        let state_manager = StateManager::new();
        state_manager.set_owner_enrolled(enrolled);
        Self {
            config,
            app_index,
            tts: Arc::new(PiperTts::new()),
            recorder: Arc::new(AudioRecorder::new()),
            whisper,
            owner_voice: Arc::new(Mutex::new(mgr)),
            ollama,
            model_router,
            history: Arc::new(Mutex::new(ConversationHistory::new(4, 180))),
            state_manager,
            model_override,
        }
    }
}
