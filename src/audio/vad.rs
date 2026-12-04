pub struct VadConfig {
    pub min_speech_ms: u32,
    pub min_silence_ms: u32,
    pub max_wait_ms: u32,
    pub sample_rate: u32,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self {
            min_speech_ms: 150,
            min_silence_ms: 500,
            max_wait_ms: 2500,
            sample_rate: 16000,
        }
    }
}

/// Bộ lọc thông cao Biquad bậc 2 (Butterworth High-Pass Filter @ 100Hz, fs=16kHz)
/// Triệt tiêu hoàn toàn tiếng ù cơ học quạt tản nhiệt laptop (25Hz-45Hz), rung chấn vỏ máy và DC offset,
/// giữ nguyên 100% âm vực giọng nói của người (100Hz - 8000Hz).
#[derive(Clone, Copy)]
pub struct HighPassFilter {
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl HighPassFilter {
    pub fn new() -> Self {
        Self {
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    pub fn process_in_place(&mut self, samples: &mut [i16]) {
        // Butterworth 2nd order HPF at 100Hz, fs=16000Hz
        const B0: f32 = 0.972614;
        const B1: f32 = -1.945228;
        const B2: f32 = 0.972614;
        const A1: f32 = -1.944480;
        const A2: f32 = 0.945978;

        for s in samples.iter_mut() {
            let x0 = *s as f32;
            let y0 = B0 * x0 + B1 * self.x1 + B2 * self.x2 - A1 * self.y1 - A2 * self.y2;
            self.x2 = self.x1;
            self.x1 = x0;
            self.y2 = self.y1;
            self.y1 = y0;
            *s = y0.clamp(-32768.0, 32767.0) as i16;
        }
    }

    /// Lọc từng mẫu chuẩn hóa [-1.0, 1.0] giữ nguyên trạng thái bộ lọc xuyên suốt phiên chạy
    #[inline]
    pub fn process_sample_f32(&mut self, x0: f32) -> f32 {
        const B0: f32 = 0.972614;
        const B1: f32 = -1.945228;
        const B2: f32 = 0.972614;
        const A1: f32 = -1.944480;
        const A2: f32 = 0.945978;

        let y0 = B0 * x0 + B1 * self.x1 + B2 * self.x2 - A1 * self.y1 - A2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x0;
        self.y2 = self.y1;
        self.y1 = y0;
        y0.clamp(-1.0, 1.0)
    }

    pub fn process_f32_in_place(&mut self, samples: &mut [f32]) {
        for s in samples.iter_mut() {
            *s = self.process_sample_f32(*s);
        }
    }
}

impl Default for HighPassFilter {
    fn default() -> Self {
        Self::new()
    }
}

pub struct SchmittTriggerVad {
    pub ambient_noise: f32,
    pub speech_trigger_threshold: f32,
    pub silence_threshold: f32,
    pub has_spoken: bool,
    pub silence_duration_ms: u32,
    pub spoken_duration_ms: u32,
}

impl SchmittTriggerVad {
    pub fn new() -> Self {
        Self {
            ambient_noise: 0.008,
            speech_trigger_threshold: 0.016,
            silence_threshold: 0.010,
            has_spoken: false,
            silence_duration_ms: 0,
            spoken_duration_ms: 0,
        }
    }

    /// Hiệu chuẩn độ ồn môi trường nền từ các khung âm thanh ban đầu
    pub fn calibrate(&mut self, ambient_rms_samples: &[f32]) {
        if ambient_rms_samples.is_empty() {
            return;
        }
        let avg_rms: f32 = ambient_rms_samples.iter().sum::<f32>() / ambient_rms_samples.len() as f32;
        self.ambient_noise = avg_rms.max(0.003).min(0.025);
        self.speech_trigger_threshold = (self.ambient_noise * 1.5)
            .max(self.ambient_noise + 0.007)
            .clamp(0.014, 0.035);
        self.silence_threshold = (self.ambient_noise * 1.15)
            .max(self.ambient_noise + 0.003)
            .clamp(0.008, 0.022);
    }

    /// Cập nhật thích nghi độ ồn nền trong lúc yên tĩnh
    pub fn update_ambient(&mut self, frame_rms: f32) {
        if !self.has_spoken && frame_rms < self.speech_trigger_threshold {
            self.ambient_noise = self.ambient_noise * 0.95 + frame_rms * 0.05;
            self.speech_trigger_threshold = (self.ambient_noise * 1.5)
                .max(self.ambient_noise + 0.007)
                .clamp(0.014, 0.035);
            self.silence_threshold = (self.ambient_noise * 1.15)
                .max(self.ambient_noise + 0.003)
                .clamp(0.008, 0.022);
        }
    }

    /// Tính toán RMS năng lượng của khung âm thanh i16 PCM (chuẩn hóa về [-1.0, 1.0])
    pub fn compute_rms(samples: &[i16]) -> f32 {
        if samples.is_empty() {
            return 0.0;
        }
        let sum_sq: f64 = samples
            .iter()
            .map(|&s| {
                let norm = s as f64 / 32768.0;
                norm * norm
            })
            .sum();
        (sum_sq / samples.len() as f64).sqrt() as f32
    }

    /// Cập nhật trạng thái VAD cho từng khung 100ms
    /// Trả về (has_spoken, should_stop)
    pub fn process_frame(&mut self, frame_rms: f32, chunk_ms: u32) -> (bool, bool) {
        if !self.has_spoken {
            if frame_rms >= self.speech_trigger_threshold {
                self.has_spoken = true;
                self.spoken_duration_ms += chunk_ms;
                self.silence_duration_ms = 0;
                (true, false)
            } else {
                self.update_ambient(frame_rms);
                (false, false)
            }
        } else {
            self.spoken_duration_ms += chunk_ms;
            if frame_rms <= self.silence_threshold {
                self.silence_duration_ms += chunk_ms;
                if self.silence_duration_ms >= 550 && self.spoken_duration_ms >= 130 {
                    // Đã phát hiện khoảng lặng tự nhiên kết thúc câu nói (550ms)
                    return (true, true);
                }
            } else {
                self.silence_duration_ms = 0;
            }
            (true, false)
        }
    }
}

impl Default for SchmittTriggerVad {
    fn default() -> Self {
        Self::new()
    }
}

use ort::session::{builder::GraphOptimizationLevel, Session};
use ort::value::Tensor;
use std::path::{Path, PathBuf};

/// Silero VAD v5 chạy cục bộ trên CPU qua ONNX Runtime (khung 512 mẫu = 32ms @ 16kHz)
pub struct SileroVad {
    session: Session,
    state: Vec<f32>,    // shape [2, 1, 128] = 256 phần tử
    context: [f32; 64], // 64 mẫu đệm ngữ cảnh của Silero VAD v5
}

impl SileroVad {
    pub const CHUNK_SAMPLES: usize = 512; // 32ms @ 16kHz
    const CONTEXT_SAMPLES: usize = 64;

    pub fn new<P: AsRef<Path>>(model_path: P) -> Result<Self, Box<dyn std::error::Error>> {
        let env = crate::audio::get_ort_env()?;
        let session = Session::builder(env)?
            .with_optimization_level(GraphOptimizationLevel::Level3)?
            .with_intra_threads(1)?
            .commit_from_file(model_path)?;

        Ok(Self {
            session,
            state: vec![0.0f32; 2 * 128],
            context: [0.0f32; Self::CONTEXT_SAMPLES],
        })
    }

    /// Tự tìm `models/vad/silero_vad.onnx` theo biến môi trường hoặc thư mục dự án
    pub fn load_default() -> Option<Self> {
        let home = dirs::home_dir().unwrap_or_default();
        let cwd = std::env::current_dir().unwrap_or_default();

        let candidates = [
            std::env::var("AI_ASSISTANT_VAD_MODEL")
                .map(PathBuf::from)
                .unwrap_or_default(),
            cwd.join("models/vad/silero_vad.onnx"),
            home.join("Projects/rust/voice-ai/models/vad/silero_vad.onnx"),
            home.join(".local/share/voice-ai/models/vad/silero_vad.onnx"),
            PathBuf::from("/usr/share/voice-ai/models/vad/silero_vad.onnx"),
        ];

        let path = candidates.into_iter().find(|p| p.exists())?;
        match Self::new(&path) {
            Ok(vad) => {
                println!("🧠 [Silero VAD v5]: Đã nạp mô hình từ {:?}", path);
                Some(vad)
            }
            Err(e) => {
                eprintln!("⚠️ Không nạp được Silero VAD ({:?}): {}", path, e);
                None
            }
        }
    }

    pub fn reset(&mut self) {
        self.state.fill(0.0);
        self.context.fill(0.0);
    }

    /// Tính xác suất có tiếng nói [0.0, 1.0] cho đúng 512 mẫu f32 [-1.0, 1.0] @ 16kHz
    pub fn process_chunk(&mut self, chunk_512: &[f32]) -> Result<f32, Box<dyn std::error::Error>> {
        if chunk_512.len() != Self::CHUNK_SAMPLES {
            return Err(format!(
                "SileroVad yêu cầu {} mẫu, nhận được {}",
                Self::CHUNK_SAMPLES,
                chunk_512.len()
            )
            .into());
        }

        // Ghép 64 mẫu ngữ cảnh trước + 512 mẫu hiện tại = 576 mẫu
        let mut input_buf = Vec::with_capacity(Self::CONTEXT_SAMPLES + Self::CHUNK_SAMPLES);
        input_buf.extend_from_slice(&self.context);
        input_buf.extend_from_slice(chunk_512);
        self.context
            .copy_from_slice(&chunk_512[Self::CHUNK_SAMPLES - Self::CONTEXT_SAMPLES..]);

        let input_tensor = Tensor::from_array((
            [1usize, Self::CONTEXT_SAMPLES + Self::CHUNK_SAMPLES],
            input_buf,
        ))?;
        let state_tensor = Tensor::from_array(([2usize, 1, 128], self.state.clone()))?;
        let sr_tensor = Tensor::from_array((Vec::<i64>::new(), vec![16000i64]))?;

        let outputs = self.session.run(ort::inputs![
            "input" => input_tensor,
            "state" => state_tensor,
            "sr" => sr_tensor
        ])?;

        let (_, prob_data): (&ort::value::Shape, &[f32]) = outputs[0].try_extract_tensor::<f32>()?;
        let (_, next_state): (&ort::value::Shape, &[f32]) = outputs[1].try_extract_tensor::<f32>()?;

        if next_state.len() == self.state.len() {
            self.state.copy_from_slice(next_state);
        }

        Ok(prob_data.first().copied().unwrap_or(0.0))
    }
}
