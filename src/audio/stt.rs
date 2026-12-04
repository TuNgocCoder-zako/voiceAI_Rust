use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState};

const BASE_WHISPER_PROMPT: &str = "Xin chào, bây giờ là mấy giờ, thời tiết hôm nay thế nào, \
    mở YouTube, mở Google Chrome, mở Firefox, mở VS Code, mở Spotify, \
    mở Facebook, mở GitHub, mở Zalo, mở Gmail, mở Terminal, \
    tăng âm lượng, giảm âm lượng, tắt tiếng, tăng độ sáng, kiểm tra pin, hẹn giờ, \
    khóa màn hình, tắt máy, cho máy đi ngủ, đăng ký giọng nói, duyệt xóa, hủy xóa, ghi chú, nhớ giúp tôi.";

struct LoadedWhisper {
    _ctx: WhisperContext,
    state: WhisperState,
}

pub struct WhisperEngine {
    cli_path: PathBuf,
    model_path: PathBuf,
    threads: usize,
    loaded: Mutex<Option<LoadedWhisper>>,
    last_used: Mutex<Instant>,
    dynamic_prompt: RwLock<String>,
    using_gpu: AtomicBool,
}

impl WhisperEngine {
    fn with_resolved(cli_path: PathBuf, model_path: PathBuf, threads: usize) -> Self {
        Self {
            cli_path,
            model_path,
            threads,
            loaded: Mutex::new(None),
            last_used: Mutex::new(Instant::now()),
            dynamic_prompt: RwLock::new(BASE_WHISPER_PROMPT.to_string()),
            using_gpu: AtomicBool::new(false),
        }
    }

    pub fn new() -> Self {
        let home = dirs::home_dir().unwrap_or_default();
        let base_dir = std::env::current_dir().unwrap_or_default();
        let cli_path = home.join(".local/bin/whisper-cli");

        let candidates = [
            std::env::var("AI_ASSISTANT_WHISPER_MODEL")
                .map(PathBuf::from)
                .unwrap_or_default(),
            base_dir.join("models/whisper/ggml-large-v3-turbo-q5_0.bin"),
            base_dir.join("models/whisper/ggml-large-v3-turbo.bin"),
            base_dir.join("models/whisper/ggml-small.bin"),
            base_dir.join("models/whisper/ggml-base.bin"),
            home.join("Projects/rust/voice-ai/models/whisper/ggml-large-v3-turbo-q5_0.bin"),
            home.join("Projects/rust/voice-ai/models/whisper/ggml-large-v3-turbo.bin"),
            home.join("Projects/rust/voice-ai/models/whisper/ggml-small.bin"),
            home.join("Projects/rust/voice-ai/models/whisper/ggml-base.bin"),
            home.join(".local/share/voice-ai/models/whisper/ggml-large-v3-turbo-q5_0.bin"),
            home.join(".local/share/voice-ai/models/whisper/ggml-large-v3-turbo.bin"),
            home.join(".local/share/voice-ai/models/whisper/ggml-small.bin"),
            home.join(".local/share/voice-ai/models/whisper/ggml-base.bin"),
            PathBuf::from("/usr/share/voice-ai/models/whisper/ggml-large-v3-turbo-q5_0.bin"),
            PathBuf::from("/usr/share/voice-ai/models/whisper/ggml-large-v3-turbo.bin"),
            PathBuf::from("/usr/share/voice-ai/models/whisper/ggml-small.bin"),
            PathBuf::from("/usr/share/voice-ai/models/whisper/ggml-base.bin"),
            home.join("Projects/python/voice-ai/models/whisper/ggml-small.bin"),
            home.join("Projects/python/voice-ai/models/whisper/ggml-base.bin"),
        ];

        let model_path = candidates
            .into_iter()
            .find(|p| p.exists())
            .unwrap_or_else(|| base_dir.join("models/whisper/ggml-base.bin"));

        let num_cpus = std::thread::available_parallelism()
            .map(|n| (n.get() / 2).max(4).min(8))
            .unwrap_or(6);

        Self::with_resolved(cli_path, model_path, num_cpus)
    }

    /// Khởi tạo engine nhẹ (ưu tiên ggml-base) cho chế độ dự phòng khi chưa có ONNX
    pub fn fast_wake_engine() -> Self {
        let home = dirs::home_dir().unwrap_or_default();
        let base_dir = std::env::current_dir().unwrap_or_default();
        let cli_path = home.join(".local/bin/whisper-cli");

        let candidates = [
            std::env::var("AI_ASSISTANT_WAKE_MODEL")
                .map(PathBuf::from)
                .unwrap_or_default(),
            base_dir.join("models/whisper/ggml-base.bin"),
            home.join("Projects/rust/voice-ai/models/whisper/ggml-base.bin"),
            home.join(".local/share/voice-ai/models/whisper/ggml-base.bin"),
            PathBuf::from("/usr/share/voice-ai/models/whisper/ggml-base.bin"),
            base_dir.join("models/whisper/ggml-small.bin"),
            home.join("Projects/rust/voice-ai/models/whisper/ggml-small.bin"),
            home.join(".local/share/voice-ai/models/whisper/ggml-small.bin"),
            PathBuf::from("/usr/share/voice-ai/models/whisper/ggml-small.bin"),
        ];

        let model_path = candidates
            .into_iter()
            .find(|p| p.exists())
            .unwrap_or_else(|| base_dir.join("models/whisper/ggml-base.bin"));

        let num_cpus = std::thread::available_parallelism()
            .map(|n| (n.get() / 2).max(4).min(8))
            .unwrap_or(6);

        Self::with_resolved(cli_path, model_path, num_cpus)
    }

    /// Bổ sung từ khóa tên ứng dụng trên máy vào Whisper Initial Prompt để nhận diện tên riêng chuẩn hơn.
    pub fn set_context_hints(&self, app_names: &[String]) {
        let mut additions = Vec::new();
        for name in app_names {
            let trimmed = name.trim();
            if trimmed.len() >= 3
                && trimmed.len() <= 28
                && !BASE_WHISPER_PROMPT
                    .to_lowercase()
                    .contains(&trimmed.to_lowercase())
                && !additions
                    .iter()
                    .any(|a: &String| a.eq_ignore_ascii_case(trimmed))
            {
                additions.push(trimmed.to_string());
                if additions.len() >= 18 {
                    break;
                }
            }
        }
        if !additions.is_empty() {
            let combined = format!("{}, mở {}.", BASE_WHISPER_PROMPT.trim_end_matches('.'), additions.join(", "));
            if let Ok(mut guard) = self.dynamic_prompt.write() {
                *guard = combined;
            }
        }
    }

    /// Giải phóng bộ nhớ VRAM/RAM của Whisper nếu nhàn rỗi quá `idle_secs` giây; trả về true nếu vừa giải phóng.
    pub fn unload_if_idle(&self, idle_secs: u64) -> bool {
        if idle_secs == 0 {
            return false;
        }
        let Ok(last) = self.last_used.lock() else {
            return false;
        };
        if last.elapsed() < Duration::from_secs(idle_secs) {
            return false;
        }
        drop(last);

        let Ok(mut guard) = self.loaded.lock() else {
            return false;
        };
        if guard.is_some() {
            *guard = None;
            return true;
        }
        false
    }

    pub fn with_threads(mut self, threads: usize) -> Self {
        self.threads = threads;
        self
    }

    pub fn with_model_path<P: AsRef<Path>>(mut self, path: P) -> Self {
        self.model_path = path.as_ref().to_path_buf();
        self
    }

    pub fn is_available(&self) -> bool {
        self.model_path.exists()
    }

    pub fn is_using_gpu(&self) -> bool {
        self.using_gpu.load(Ordering::Relaxed)
    }

    fn init_whisper_backend(
        model_str: &str,
        use_gpu: bool,
        gpu_device: Option<i32>,
    ) -> Result<LoadedWhisper, Box<dyn std::error::Error>> {
        let mut cparams = WhisperContextParameters::default();
        cparams.use_gpu(use_gpu);
        if use_gpu {
            if let Some(dev) = gpu_device {
                cparams.gpu_device(dev);
            }
        }
        let ctx = WhisperContext::new_with_params(model_str, cparams)
            .map_err(|e| format!("Lỗi nạp WhisperContext ({}): {:?}", model_str, e))?;
        let state = ctx
            .create_state()
            .map_err(|e| format!("Không tạo được WhisperState: {:?}", e))?;
        Ok(LoadedWhisper { _ctx: ctx, state })
    }

    /// Nạp sẵn mô hình Whisper vào RAM/VRAM một lần duy nhất khi khởi động daemon
    pub fn preload(&self) -> Result<(), Box<dyn std::error::Error>> {
        if !self.model_path.exists() {
            return Err(format!("Không tìm thấy model Whisper tại {:?}", self.model_path).into());
        }
        let mut guard = self.loaded.lock().unwrap();
        if guard.is_none() {
            let model_str = self
                .model_path
                .to_str()
                .ok_or("Đường dẫn model Whisper không phải UTF-8 hợp lệ")?;
            let want_gpu = cfg!(feature = "whisper-vulkan")
                && std::env::var("AI_ASSISTANT_WHISPER_CPU_ONLY").is_err();
            let gpu_device = std::env::var("AI_ASSISTANT_WHISPER_GPU")
                .ok()
                .and_then(|v| v.parse::<i32>().ok());

            let (loaded, active_gpu) = if want_gpu {
                match Self::init_whisper_backend(model_str, true, gpu_device) {
                    Ok(loaded) => (loaded, true),
                    Err(gpu_err) => {
                        eprintln!(
                            "⚠️ Không khởi tạo được Whisper Vulkan GPU ({}) -> tự động chuyển sang CPU RAM...",
                            gpu_err
                        );
                        (Self::init_whisper_backend(model_str, false, None)?, false)
                    }
                }
            } else {
                (Self::init_whisper_backend(model_str, false, None)?, false)
            };

            self.using_gpu.store(active_gpu, Ordering::Relaxed);
            println!(
                "⚡ [Whisper Native {}]: Đã nạp sẵn model {:?} và khởi tạo bộ đệm suy luận.",
                if active_gpu { "Vulkan GPU" } else { "CPU RAM" },
                self.model_path
            );
            *guard = Some(loaded);
        }
        if let Ok(mut last) = self.last_used.lock() {
            *last = Instant::now();
        }
        Ok(())
    }

    /// Nhận diện giọng nói trực tiếp từ bộ đệm PCM 16kHz mono i16 trong RAM (0 disk I/O)
    pub fn transcribe_samples(
        &self,
        samples_i16: &[i16],
    ) -> Result<String, Box<dyn std::error::Error>> {
        if samples_i16.is_empty() {
            return Ok(String::new());
        }

        self.preload()?;
        if let Ok(mut last) = self.last_used.lock() {
            *last = Instant::now();
        }

        let mut audio_f32 = vec![0.0f32; samples_i16.len()];
        whisper_rs::convert_integer_to_float_audio(samples_i16, &mut audio_f32)
            .map_err(|e| format!("Lỗi chuyển đổi PCM -> f32: {:?}", e))?;

        let mut guard = self.loaded.lock().unwrap();
        let loaded = guard.as_mut().ok_or("WhisperState chưa sẵn sàng")?;
        let state = &mut loaded.state;

        let prompt_str = self
            .dynamic_prompt
            .read()
            .map(|g| g.clone())
            .unwrap_or_else(|_| BASE_WHISPER_PROMPT.to_string());

        let is_turbo_or_large = self
            .model_path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.contains("turbo") || n.contains("large"))
            .unwrap_or(false);

        let strategy = if is_turbo_or_large {
            SamplingStrategy::Greedy { best_of: 1 }
        } else {
            SamplingStrategy::BeamSearch {
                beam_size: 2,
                patience: -1.0,
            }
        };

        let mut params = FullParams::new(strategy);
        params.set_n_threads(self.threads as i32);
        params.set_language(Some("vi"));
        params.set_translate(false);
        params.set_initial_prompt(&prompt_str);
        params.set_no_context(true);
        params.set_single_segment(true);
        params.set_no_timestamps(true);
        params.set_no_speech_thold(0.6);
        params.set_temperature(0.0);
        params.set_temperature_inc(0.0);
        params.set_suppress_blank(true);
        params.set_suppress_nst(true);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);

        state
            .full(params, &audio_f32)
            .map_err(|e| format!("Lỗi suy luận Whisper: {:?}", e))?;

        let num_segments = state.full_n_segments();
        let mut parts: Vec<String> = Vec::with_capacity(num_segments.max(0) as usize);
        for i in 0..num_segments {
            if let Some(seg) = state.get_segment(i) {
                if let Ok(seg_text) = seg.to_str_lossy() {
                    let trimmed = seg_text.trim();
                    if !trimmed.is_empty() {
                        parts.push(trimmed.to_string());
                    }
                }
            }
        }

        let text = parts.join(" ").trim().to_string();
        if is_hallucination(&text) {
            return Ok(String::new());
        }
        Ok(text)
    }

    /// Giữ lại tương thích khi cần phiên âm trực tiếp từ tệp WAV ngoài
    pub fn transcribe_wav<P: AsRef<Path>>(
        &self,
        wav_path: P,
    ) -> Result<String, Box<dyn std::error::Error>> {
        if !self.cli_path.exists() || !self.model_path.exists() {
            return Err("Whisper CLI hoặc model không khả dụng".into());
        }

        let output = Command::new(&self.cli_path)
            .args([
                "-m",
                self.model_path.to_str().unwrap_or_default(),
                "-f",
                wav_path.as_ref().to_str().unwrap_or_default(),
                "-l",
                "vi",
                "-nt",
                "-np",
                "-nf",
                "--suppress-nst",
                "-t",
                &self.threads.to_string(),
            ])
            .output()?;

        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr);
            return Err(format!("Lỗi chạy Whisper: {}", err).into());
        }

        let raw = String::from_utf8_lossy(&output.stdout);
        let mut clean_lines: Vec<&str> = Vec::new();
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("read_audio_data:") || trimmed.is_empty() {
                continue;
            }
            clean_lines.push(trimmed);
        }

        let text = clean_lines.join(" ").trim().to_string();
        if is_hallucination(&text) {
            return Ok(String::new());
        }
        Ok(text)
    }
}

fn is_hallucination(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() || t.len() < 2 {
        return true;
    }
    if t == "." || t == ".." || t == "..." || t == "!" || t == "?" {
        return true;
    }

    if (t.starts_with('(') && t.ends_with(')'))
        || (t.starts_with('[') && t.ends_with(']'))
        || (t.starts_with('*') && t.ends_with('*'))
        || t.eq_ignore_ascii_case("*s*")
    {
        return true;
    }

    let lower = t.to_lowercase();
    const YOUTUBE_HALLUCINATIONS: &[&str] = &[
        "video hấp dẫn",
        "subscribe",
        "đăng ký kênh",
        "ghiền mình",
        "cảm ơn các bạn",
        "hẹn gặp lại",
        "chúc các bạn",
        "theo dõi kênh",
        "nhấn chuông",
        "like và share",
        "đóng hộng",
    ];
    for &pattern in YOUTUBE_HALLUCINATIONS {
        if lower.contains(pattern) {
            return true;
        }
    }

    let words: Vec<&str> = t.split_whitespace().collect();
    if words.len() >= 4 {
        let mut unique = std::collections::HashSet::new();
        for &w in &words {
            unique.insert(w.to_lowercase());
        }
        let ratio = unique.len() as f64 / words.len() as f64;
        if ratio < 0.4 {
            return true;
        }
    }

    false
}

impl Default for WhisperEngine {
    fn default() -> Self {
        Self::new()
    }
}
