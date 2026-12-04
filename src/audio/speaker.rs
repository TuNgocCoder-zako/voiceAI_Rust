use crate::audio::capture::AudioRecorder;
use crate::audio::vad::SileroVad;
use ort::session::{builder::GraphOptimizationLevel, Session};
use ort::value::Tensor;
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub const SPEAKER_SAMPLE_RATE: usize = 16000;
pub const SPEAKER_MODEL_FILE: &str = "campplus_sv_zh_en_16k.onnx";
pub const ENROLL_REQUIRED_SHOTS: usize = 5;
pub const CURRENT_PROFILE_VERSION: u32 = 3;

const FRAME_LENGTH: usize = 400; // 25 ms @ 16 kHz
const FRAME_SHIFT: usize = 160; // 10 ms @ 16 kHz
const FFT_SIZE: usize = 512;
const NUM_FFT_BINS: usize = FFT_SIZE / 2; // 256
const NUM_MEL_BINS: usize = 80;
const LOW_FREQ_HZ: f64 = 20.0;
const HIGH_FREQ_HZ: f64 = 7600.0;
const PREEMPH_COEFF: f32 = 0.97;

// Ngưỡng hiệu chuẩn thực tế từ log CAM++ tiếng Việt + tiếng Anh ngắn ("Alexa", "bye"):
// - Wake word ("Alexa" -> "Alexa"): chủ nhân ~0.44-0.75, người lạ/nhiễu/loa TTS ~0.06-0.25
// - Câu nói ngắn (< 1.0s voiced như "bye", "tạm biệt"): chủ nhân ~0.33-0.55
// - Câu lệnh dài (>= 1.0s voiced): chủ nhân ~0.40-0.68
pub const DEFAULT_VERIFY_THRESHOLD: f32 = 0.42;
pub const DEFAULT_SENSITIVE_BOOST: f32 = 0.0;
pub const DEFAULT_CROSS_PHRASE_SENSITIVE_THR: f32 = 0.35;
pub const DEFAULT_MANUAL_CROSS_PHRASE_THR: f32 = 0.38;
pub const DEFAULT_MATCHED_SENSITIVE_THR: f32 = 0.40;
pub const DEFAULT_SHORT_SPEECH_THR: f32 = 0.33;
pub const DEFAULT_ONE_BREATH_FLOOR: f32 = 0.28;
const ADAPTIVE_MIN_MARGIN: f32 = 0.14;
const ADAPTIVE_EMA_ALPHA: f32 = 0.05;
const ADAPTIVE_ANCHOR_FLOOR: f32 = 0.88;

static PROFILE_NEEDS_RELOAD: AtomicBool = AtomicBool::new(false);
static ENROLL_REQUESTED: AtomicBool = AtomicBool::new(false);

pub fn request_voice_enrollment() {
    ENROLL_REQUESTED.store(true, Ordering::SeqCst);
}

pub fn has_pending_voice_enrollment() -> bool {
    ENROLL_REQUESTED.load(Ordering::SeqCst)
}

pub fn take_voice_enrollment_request() -> bool {
    ENROLL_REQUESTED.swap(false, Ordering::SeqCst)
}

pub fn mark_owner_profile_dirty() {
    PROFILE_NEEDS_RELOAD.store(true, Ordering::SeqCst);
}

pub fn reset_saved_owner_profile() -> Result<bool, String> {
    let path = default_owner_profile_path();
    let existed = path.exists();
    if existed {
        std::fs::remove_file(&path).map_err(|e| format!("Không thể xóa hồ sơ giọng: {}", e))?;
    }
    mark_owner_profile_dirty();
    Ok(existed)
}

pub fn is_owner_profile_enrolled_on_disk() -> bool {
    let path = default_owner_profile_path();
    std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<OwnerVoiceProfile>(&s).ok())
        .map(|p| p.enabled && !p.anchor_centroid.is_empty())
        .unwrap_or(false)
}

fn format_profile_status(prof: Option<&OwnerVoiceProfile>, model_ok: bool) -> String {
    match prof {
        Some(p) if p.enabled => format!(
            "Hồ sơ giọng chủ nhân đang BẬT ({} mẫu gốc, ngưỡng xác minh {:.2}, thích nghi wake {} lần, học câu nói {} lần, mô hình ONNX: {}).",
            p.sample_embeddings.len(),
            p.verify_threshold,
            p.adaptive_updates,
            p.speech_updates,
            if model_ok { "sẵn sàng" } else { "thiếu model" }
        ),
        Some(_) => "Hồ sơ giọng chủ nhân hiện đang tạm tắt.".to_string(),
        None => format!(
            "Chưa đăng ký giọng chủ nhân (mô hình ONNX: {}). Bạn hãy chạy './setup.sh' hoặc 'ai-voice' để gọi 'Alexa' 5 lần trước khi sử dụng.",
            if model_ok { "sẵn sàng" } else { "chưa sẵn sàng" }
        ),
    }
}

pub fn owner_profile_status_summary() -> String {
    let model_ok = SpeakerEmbedder::resolve_model_path().is_some();
    let path = default_owner_profile_path();
    let prof = OwnerVoiceManager::read_profile_from_disk(&path);
    format_profile_status(prof.as_ref(), model_ok)
}

fn mel_scale(freq_hz: f64) -> f64 {
    1127.0 * (1.0 + freq_hz / 700.0).ln()
}

struct KaldiFbankConfig {
    window: [f32; FRAME_LENGTH],
    mel_bins: Vec<(usize, Vec<f32>)>,
    twiddles_re: [f64; FFT_SIZE / 2],
    twiddles_im: [f64; FFT_SIZE / 2],
}

impl KaldiFbankConfig {
    fn new() -> Self {
        // Povey window: pow(0.5 - 0.5 * cos(2*pi*i/(L-1)), 0.85)
        let mut window = [0.0f32; FRAME_LENGTH];
        let a = (2.0 * PI) / (FRAME_LENGTH - 1) as f64;
        for (i, slot) in window.iter_mut().enumerate() {
            *slot = (0.5 - 0.5 * (a * i as f64).cos()).powf(0.85) as f32;
        }

        // Kaldi HTK Mel filterbanks
        let fft_bin_width = SPEAKER_SAMPLE_RATE as f64 / FFT_SIZE as f64;
        let mel_low = mel_scale(LOW_FREQ_HZ);
        let mel_high = mel_scale(HIGH_FREQ_HZ);
        let mel_delta = (mel_high - mel_low) / (NUM_MEL_BINS + 1) as f64;

        let mut mel_bins = Vec::with_capacity(NUM_MEL_BINS);
        for bin in 0..NUM_MEL_BINS {
            let left_mel = mel_low + bin as f64 * mel_delta;
            let center_mel = mel_low + (bin + 1) as f64 * mel_delta;
            let right_mel = mel_low + (bin + 2) as f64 * mel_delta;

            let mut first = None;
            let mut weights = Vec::new();
            for k in 0..NUM_FFT_BINS {
                let freq = fft_bin_width * k as f64;
                let mel = mel_scale(freq);
                if mel > left_mel && mel < right_mel {
                    let w = if mel <= center_mel {
                        (mel - left_mel) / (center_mel - left_mel)
                    } else {
                        (right_mel - mel) / (right_mel - center_mel)
                    };
                    if first.is_none() {
                        first = Some(k);
                    }
                    weights.push(w as f32);
                } else if first.is_some() {
                    break;
                }
            }
            mel_bins.push((first.unwrap_or(0), weights));
        }

        let mut twiddles_re = [0.0f64; FFT_SIZE / 2];
        let mut twiddles_im = [0.0f64; FFT_SIZE / 2];
        for k in 0..(FFT_SIZE / 2) {
            let angle = -2.0 * PI * k as f64 / FFT_SIZE as f64;
            twiddles_re[k] = angle.cos();
            twiddles_im[k] = angle.sin();
        }

        Self {
            window,
            mel_bins,
            twiddles_re,
            twiddles_im,
        }
    }

    /// 512-point radix-2 FFT returning power spectrum on bins 0..256
    fn power_spectrum_512(&self, frame: &[f32; FFT_SIZE], out_power: &mut [f32; NUM_FFT_BINS]) {
        let mut re = [0.0f64; FFT_SIZE];
        let mut im = [0.0f64; FFT_SIZE];

        // Bit-reversal permutation (9 bits for 512)
        for i in 0..FFT_SIZE {
            let rev = (i as u16).reverse_bits() >> 7;
            re[rev as usize] = frame[i] as f64;
        }

        let mut half = 1usize;
        while half < FFT_SIZE {
            let step = half * 2;
            let tw_stride = FFT_SIZE / step;
            for start in (0..FFT_SIZE).step_by(step) {
                for j in 0..half {
                    let tw_idx = j * tw_stride;
                    let wr = self.twiddles_re[tw_idx];
                    let wi = self.twiddles_im[tw_idx];

                    let idx_even = start + j;
                    let idx_odd = idx_even + half;
                    let tr = wr * re[idx_odd] - wi * im[idx_odd];
                    let ti = wr * im[idx_odd] + wi * re[idx_odd];

                    re[idx_odd] = re[idx_even] - tr;
                    im[idx_odd] = im[idx_even] - ti;
                    re[idx_even] += tr;
                    im[idx_even] += ti;
                }
            }
            half = step;
        }

        for k in 0..NUM_FFT_BINS {
            out_power[k] = (re[k] * re[k] + im[k] * im[k]) as f32;
        }
    }
}

fn shared_fbank_config() -> &'static KaldiFbankConfig {
    static CACHE: OnceLock<KaldiFbankConfig> = OnceLock::new();
    CACHE.get_or_init(KaldiFbankConfig::new)
}

/// Trích xuất 80-dim Log Mel Fbank chuẩn Kaldi / 3D-Speaker kèm Global-Mean Normalization.
/// Trả về `(num_frames, flattened_row_major_f32)`.
pub fn extract_kaldi_fbank_80(samples_16k: &[f32]) -> (usize, Vec<f32>) {
    if samples_16k.is_empty() {
        return (0, Vec::new());
    }
    let cfg = shared_fbank_config();
    let num_samples = samples_16k.len() as isize;
    let num_frames = ((num_samples + (FRAME_SHIFT as isize / 2)) / FRAME_SHIFT as isize).max(0) as usize;
    if num_frames == 0 {
        return (0, Vec::new());
    }

    let mut features = vec![0.0f32; num_frames * NUM_MEL_BINS];
    let mut frame_buf = [0.0f32; FFT_SIZE];
    let mut power = [0.0f32; NUM_FFT_BINS];
    let mut col_sum = [0.0f64; NUM_MEL_BINS];

    for f in 0..num_frames {
        let midpoint = (FRAME_SHIFT * f + FRAME_SHIFT / 2) as isize;
        let start = midpoint - (FRAME_LENGTH as isize / 2);

        // Reflection padding tại biên giống kaldi-native-fbank (snip_edges = false)
        for s in 0..FRAME_LENGTH {
            let mut idx = start + s as isize;
            while idx < 0 || idx >= num_samples {
                if idx < 0 {
                    idx = -idx - 1;
                } else {
                    idx = 2 * num_samples - 1 - idx;
                }
            }
            frame_buf[s] = samples_16k[idx as usize];
        }
        frame_buf[FRAME_LENGTH..].fill(0.0);

        // 1. Remove DC offset
        let sum: f32 = frame_buf[..FRAME_LENGTH].iter().sum();
        let mean = sum / FRAME_LENGTH as f32;
        for x in &mut frame_buf[..FRAME_LENGTH] {
            *x -= mean;
        }

        // 2. Preemphasis (0.97)
        for i in (1..FRAME_LENGTH).rev() {
            frame_buf[i] -= PREEMPH_COEFF * frame_buf[i - 1];
        }
        frame_buf[0] -= PREEMPH_COEFF * frame_buf[0];

        // 3. Povey window
        for i in 0..FRAME_LENGTH {
            frame_buf[i] *= cfg.window[i];
        }

        // 4. Power spectrum & 80 Mel bins
        cfg.power_spectrum_512(&frame_buf, &mut power);
        let row_offset = f * NUM_MEL_BINS;
        for (bin, (first_k, weights)) in cfg.mel_bins.iter().enumerate() {
            let mut energy = 0.0f32;
            for (offset, &w) in weights.iter().enumerate() {
                energy += power[first_k + offset] * w;
            }
            let log_e = energy.max(f32::EPSILON).ln();
            features[row_offset + bin] = log_e;
            col_sum[bin] += log_e as f64;
        }
    }

    // 5. feature_normalize_type = "global-mean"
    let inv_t = 1.0 / num_frames as f64;
    let mut col_mean = [0.0f32; NUM_MEL_BINS];
    for bin in 0..NUM_MEL_BINS {
        col_mean[bin] = (col_sum[bin] * inv_t) as f32;
    }
    for f in 0..num_frames {
        let row = &mut features[f * NUM_MEL_BINS..(f + 1) * NUM_MEL_BINS];
        for bin in 0..NUM_MEL_BINS {
            row[bin] -= col_mean[bin];
        }
    }

    (num_frames, features)
}

pub fn l2_normalize(v: &mut [f32]) {
    let norm_sq: f32 = v.iter().map(|&x| x * x).sum();
    let norm = norm_sq.sqrt();
    if norm > 1e-8 {
        let inv = 1.0 / norm;
        for x in v.iter_mut() {
            *x *= inv;
        }
    }
}

pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0f32;
    let mut na = 0.0f32;
    let mut nb = 0.0f32;
    for (&x, &y) in a.iter().zip(b.iter()) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    let denom = (na.sqrt() * nb.sqrt()).max(1e-8);
    (dot / denom).clamp(-1.0, 1.0)
}

/// Cắt gọn phần khoảng lặng đầu/cuối quanh từ khóa "Alexa" dựa vào chuỗi khung VAD 512 mẫu (32ms/khung)
/// trong cửa sổ ~1.22s cuối cùng để tránh lẫn lời nói thừa trước khi gọi từ khóa.
pub fn extract_active_speech_from_frames(frames: &[([f32; 512], f32)]) -> Vec<f32> {
    if frames.is_empty() {
        return Vec::new();
    }

    let tail_start = frames.len().saturating_sub(38);
    let tail = &frames[tail_start..];

    let mut active_indices = Vec::new();
    for (idx, (samples, vad_prob)) in tail.iter().enumerate() {
        let rms = (samples.iter().map(|&s| s * s).sum::<f32>() / samples.len() as f32).sqrt();
        if *vad_prob >= 0.20 || rms >= 0.018 {
            active_indices.push(idx);
        }
    }

    let (start_idx, end_idx) = if let (Some(&first), Some(&last)) =
        (active_indices.first(), active_indices.last())
    {
        let mut s = first.saturating_sub(3);
        let mut e = (last + 3).min(tail.len() - 1);
        while e + 1 - s < 18 && (s > 0 || e + 1 < tail.len()) {
            if s > 0 {
                s -= 1;
            }
            if e + 1 - s < 18 && e + 1 < tail.len() {
                e += 1;
            }
        }
        (s, e)
    } else {
        let s = tail.len().saturating_sub(32);
        (s, tail.len() - 1)
    };

    let mut out = Vec::with_capacity((end_idx - start_idx + 1) * 512);
    for (samples, _) in &tail[start_idx..=end_idx] {
        out.extend_from_slice(samples);
    }
    out
}

/// Lọc bỏ các đoạn im lặng / tiếng vang đầu-cuối trong mẫu câu lệnh `i16` bằng Silero VAD
/// (fallback về lọc năng lượng nếu thiếu VAD) để embedding phản ánh đúng giọng người nói.
pub fn extract_voiced_speech_i16(
    samples_i16: &[i16],
    mut vad: Option<&mut SileroVad>,
) -> Vec<f32> {
    let mut f32_buf = Vec::with_capacity(samples_i16.len());
    for &s in samples_i16 {
        f32_buf.push(s as f32 / 32768.0);
    }

    if let Some(v) = vad.as_deref_mut() {
        if f32_buf.len() >= SileroVad::CHUNK_SAMPLES * 8 {
            v.reset();
            let chunks: Vec<&[f32]> = f32_buf.chunks_exact(SileroVad::CHUNK_SAMPLES).collect();
            let mut keep = vec![false; chunks.len()];
            for (idx, chunk) in chunks.iter().enumerate() {
                let prob = v.process_chunk(chunk).unwrap_or(0.0);
                if prob >= 0.16 {
                    let s = idx.saturating_sub(3);
                    let e = (idx + 3).min(chunks.len() - 1);
                    for k in &mut keep[s..=e] {
                        *k = true;
                    }
                }
            }
            v.reset();

            let kept_count = keep.iter().filter(|&&b| b).count();
            if kept_count >= 5 {
                let mut voiced = Vec::with_capacity(kept_count * SileroVad::CHUNK_SAMPLES);
                for (chunk, &ok) in chunks.iter().zip(keep.iter()) {
                    if ok {
                        voiced.extend_from_slice(chunk);
                    }
                }
                return voiced;
            }
        }
    }

    trim_energy_edges(&f32_buf).to_vec()
}

/// Kiểm tra chất lượng đoạn âm thanh mẫu trước khi trích xuất embedding đăng ký (5 lần gọi Alexa).
pub fn evaluate_sample_quality(samples_16k: &[f32]) -> Result<(f32, f32), String> {
    let dur = samples_16k.len() as f32 / SPEAKER_SAMPLE_RATE as f32;
    if samples_16k.len() < 5120 {
        return Err(format!(
            "Mẫu quá ngắn ({:.2}s), vui lòng nói rõ 'Alexa' dài hơn chút.",
            dur
        ));
    }

    let mut sum_sq = 0.0f64;
    let mut peak = 0.0f32;
    for &s in samples_16k {
        let a = s.abs();
        if a > peak {
            peak = a;
        }
        sum_sq += (s as f64) * (s as f64);
    }
    let rms = (sum_sq / samples_16k.len() as f64).sqrt() as f32;

    if rms < 0.008 {
        return Err("Giọng quá nhỏ hoặc chỉ có tiếng ồn nền, vui lòng gọi 'Alexa' gần hơn.".to_string());
    }
    if peak >= 0.995 {
        return Err("Âm thanh bị quá tải/vỡ tiếng (clipping), vui lòng gọi bình thường.".to_string());
    }
    Ok((rms, dur))
}

pub struct SpeakerEmbedder {
    session: Session,
}

impl SpeakerEmbedder {
    pub fn resolve_model_path() -> Option<PathBuf> {
        let home = dirs::home_dir().unwrap_or_default();
        let cwd = std::env::current_dir().unwrap_or_default();

        let env_path = std::env::var("AI_ASSISTANT_SPEAKER_MODEL")
            .ok()
            .map(PathBuf::from)
            .unwrap_or_default();

        let candidates = [
            env_path,
            cwd.join("models/speaker").join(SPEAKER_MODEL_FILE),
            home.join("Projects/rust/voice-ai/models/speaker")
                .join(SPEAKER_MODEL_FILE),
            home.join(".local/share/voice-ai/models/speaker")
                .join(SPEAKER_MODEL_FILE),
            PathBuf::from("/usr/share/voice-ai/models/speaker")
                .join(SPEAKER_MODEL_FILE),
        ];

        candidates.into_iter().find(|p| p.exists())
    }

    pub fn load_default() -> Option<Self> {
        let path = Self::resolve_model_path()?;
        match Self::load_from_path(&path) {
            Ok(emb) => {
                println!("🧬 [Speaker ID]: Đã nạp mô hình nhận diện chủ nhân từ {:?}", path);
                Some(emb)
            }
            Err(e) => {
                eprintln!("⚠️ [Speaker ID]: Không nạp được mô hình từ {:?}: {}", path, e);
                None
            }
        }
    }

    pub fn load_from_path<P: AsRef<Path>>(path: P) -> Result<Self, Box<dyn std::error::Error>> {
        let env = crate::audio::get_ort_env()?;
        let session = Session::builder(env)?
            .with_optimization_level(GraphOptimizationLevel::Level3)?
            .with_intra_threads(2)?
            .commit_from_file(path.as_ref())?;
        Ok(Self { session })
    }

    pub fn extract_embedding(&mut self, samples_16k: &[f32]) -> Result<Vec<f32>, String> {
        if samples_16k.len() < 4800 {
            return Err(format!(
                "Đoạn âm thanh quá ngắn ({} mẫu < 4800)",
                samples_16k.len()
            ));
        }

        let (num_frames, fbank) = extract_kaldi_fbank_80(samples_16k);
        if num_frames < 15 {
            return Err(format!("Số khung Fbank quá ít ({})", num_frames));
        }

        let input_tensor = Tensor::from_array(([1usize, num_frames, NUM_MEL_BINS], fbank))
            .map_err(|e| format!("Lỗi tạo tensor Fbank: {}", e))?;
        let outputs = self
            .session
            .run(ort::inputs![input_tensor])
            .map_err(|e| format!("Lỗi suy luận ONNX Speaker ID: {}", e))?;
        let (_, raw): (&ort::value::Shape, &[f32]) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("Lỗi đọc vector embedding: {}", e))?;

        let mut vec = raw.to_vec();
        if vec.is_empty() {
            return Err("Embedding trả về rỗng".to_string());
        }
        l2_normalize(&mut vec);
        Ok(vec)
    }

    pub fn extract_embedding_i16(&mut self, samples_i16: &[i16]) -> Result<Vec<f32>, String> {
        let mut f32_buf = Vec::with_capacity(samples_i16.len());
        for &s in samples_i16 {
            f32_buf.push(s as f32 / 32768.0);
        }
        // Cắt bớt im lặng biên nếu bản ghi i16 còn dư
        let trimmed = trim_energy_edges(&f32_buf);
        self.extract_embedding(trimmed)
    }
}

fn trim_energy_edges(samples: &[f32]) -> &[f32] {
    if samples.len() <= 9600 {
        return samples;
    }
    let chunk_len = 320; // 20ms
    let mut max_rms = 0.0f32;
    let mut chunk_rms = Vec::with_capacity(samples.len() / chunk_len + 1);
    for ch in samples.chunks(chunk_len) {
        let rms = (ch.iter().map(|&s| s * s).sum::<f32>() / ch.len() as f32).sqrt();
        if rms > max_rms {
            max_rms = rms;
        }
        chunk_rms.push(rms);
    }
    let thr = (max_rms * 0.28).max(0.025);
    let first = chunk_rms.iter().position(|&r| r >= thr);
    let last = chunk_rms.iter().rposition(|&r| r >= thr);
    match (first, last) {
        (Some(f), Some(l)) if l > f => {
            let s = f.saturating_sub(4) * chunk_len;
            let e = ((l + 5) * chunk_len).min(samples.len());
            if e - s >= 6400 {
                &samples[s..e]
            } else {
                samples
            }
        }
        _ => samples,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OwnerVoiceProfile {
    pub version: u32,
    pub model_id: String,
    pub anchor_centroid: Vec<f32>,
    pub adaptive_centroid: Vec<f32>,
    #[serde(default)]
    pub speech_centroid: Option<Vec<f32>>,
    #[serde(default)]
    pub speech_updates: u64,
    pub sample_embeddings: Vec<Vec<f32>>,
    pub adaptive_updates: u64,
    pub verify_threshold: f32,
    pub sensitive_threshold: f32,
    pub enabled: bool,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub enum VerifyOutcome {
    NotEnrolled,
    Accepted {
        score: f32,
        threshold: f32,
        adapted: bool,
    },
    Rejected {
        score: f32,
        threshold: f32,
    },
    AudioError(String),
}

impl VerifyOutcome {
    pub fn is_allowed(&self) -> bool {
        matches!(
            self,
            VerifyOutcome::NotEnrolled | VerifyOutcome::Accepted { .. } | VerifyOutcome::AudioError(_)
        )
    }

    pub fn is_strictly_allowed(&self) -> bool {
        matches!(self, VerifyOutcome::NotEnrolled | VerifyOutcome::Accepted { .. })
    }

    /// Xác thực nghiêm ngặt (fail-closed): chỉ cho phép khi đã đăng ký và giọng khớp chủ nhân.
    pub fn is_owner_verified(&self) -> bool {
        matches!(self, VerifyOutcome::Accepted { .. })
    }
}

pub fn default_owner_profile_path() -> PathBuf {
    if let Ok(p) = std::env::var("AI_ASSISTANT_OWNER_PROFILE") {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    let dir = dirs::data_local_dir()
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".local/share"))
        .join("voice-ai");
    let _ = std::fs::create_dir_all(&dir);
    dir.join("owner_voice.json")
}

pub fn build_profile_from_embeddings(
    sample_embeddings: Vec<Vec<f32>>,
    verify_threshold: f32,
) -> Result<OwnerVoiceProfile, String> {
    if sample_embeddings.is_empty() {
        return Err("Danh sách mẫu giọng trống".to_string());
    }
    let dim = sample_embeddings[0].len();
    if dim == 0 || sample_embeddings.iter().any(|e| e.len() != dim) {
        return Err("Kích thước vector embedding không đồng nhất".to_string());
    }

    let mut centroid = vec![0.0f32; dim];
    let mut normalized_samples = Vec::with_capacity(sample_embeddings.len());
    for mut emb in sample_embeddings {
        l2_normalize(&mut emb);
        for (c, &x) in centroid.iter_mut().zip(emb.iter()) {
            *c += x;
        }
        normalized_samples.push(emb);
    }
    l2_normalize(&mut centroid);

    Ok(OwnerVoiceProfile {
        version: CURRENT_PROFILE_VERSION,
        model_id: "campplus_sv_zh_en_16k".to_string(),
        anchor_centroid: centroid.clone(),
        adaptive_centroid: centroid,
        speech_centroid: None,
        speech_updates: 0,
        sample_embeddings: normalized_samples,
        adaptive_updates: 0,
        verify_threshold,
        sensitive_threshold: DEFAULT_MATCHED_SENSITIVE_THR,
        enabled: true,
        updated_at: chrono::Local::now().to_rfc3339(),
    })
}

pub struct OwnerVoiceManager {
    profile_path: PathBuf,
    profile: Option<OwnerVoiceProfile>,
    embedder: Option<SpeakerEmbedder>,
    last_enroll_consistency: Option<f32>,
}

impl OwnerVoiceManager {
    pub fn load_default() -> Self {
        let path = default_owner_profile_path();
        Self::load_with_path(path, SpeakerEmbedder::load_default())
    }

    pub fn load_with_path(profile_path: PathBuf, embedder: Option<SpeakerEmbedder>) -> Self {
        let profile = Self::read_profile_from_disk(&profile_path);
        if let Some(ref p) = profile {
            println!(
                "🔐 [Owner Voice]: Đã nạp hồ sơ giọng chủ nhân (enabled={}, ngưỡng={:.2}/{:.2}, thích nghi={} lần).",
                p.enabled, p.verify_threshold, p.sensitive_threshold, p.adaptive_updates
            );
        } else {
            println!("🔓 [Owner Voice]: Chưa đăng ký giọng chủ nhân (dùng 'Đăng ký giọng nói' hoặc --enroll).");
        }
        Self {
            profile_path,
            profile,
            embedder,
            last_enroll_consistency: None,
        }
    }

    fn read_profile_from_disk(path: &Path) -> Option<OwnerVoiceProfile> {
        let raw = std::fs::read_to_string(path).ok()?;
        let mut prof: OwnerVoiceProfile = serde_json::from_str(&raw).ok()?;
        l2_normalize(&mut prof.anchor_centroid);
        l2_normalize(&mut prof.adaptive_centroid);
        if let Some(ref mut sc) = prof.speech_centroid {
            l2_normalize(sc);
        }
        // Tự nâng cấp ngưỡng quá chặt từ profile v1 sang v2 được hiệu chuẩn cho tiếng Việt + Alexa
        if prof.version < CURRENT_PROFILE_VERSION {
            prof.version = CURRENT_PROFILE_VERSION;
            prof.verify_threshold = DEFAULT_VERIFY_THRESHOLD;
            prof.sensitive_threshold = DEFAULT_MATCHED_SENSITIVE_THR;
        }
        Some(prof)
    }

    pub fn reload_from_disk(&mut self) {
        self.profile = Self::read_profile_from_disk(&self.profile_path);
    }

    pub fn reload_if_dirty(&mut self) {
        if PROFILE_NEEDS_RELOAD.swap(false, Ordering::SeqCst) {
            self.reload_from_disk();
        }
    }

    pub fn is_model_available(&self) -> bool {
        self.embedder.is_some()
    }

    pub fn is_enrolled_active(&mut self) -> bool {
        self.reload_if_dirty();
        self.profile.as_ref().map(|p| p.enabled).unwrap_or(false) && self.embedder.is_some()
    }

    pub fn has_saved_profile(&mut self) -> bool {
        self.reload_if_dirty();
        self.profile.is_some()
    }

    pub fn extract_embedding(&mut self, samples_16k: &[f32]) -> Result<Vec<f32>, String> {
        let emb = self
            .embedder
            .as_mut()
            .ok_or_else(|| "Chưa nạp mô hình nhận diện giọng nói ONNX.".to_string())?;
        emb.extract_embedding(samples_16k)
    }

    pub fn enroll_embeddings(&mut self, samples: Vec<Vec<f32>>) -> Result<OwnerVoiceProfile, String> {
        let thr = std::env::var("AI_ASSISTANT_OWNER_THRESHOLD")
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .map(|v| v.clamp(0.30, 0.90))
            .unwrap_or(DEFAULT_VERIFY_THRESHOLD);

        let prof = build_profile_from_embeddings(samples, thr)?;

        // Đánh giá độ nhất quán nội bộ của 5 lần gọi Alexa
        let mut min_sim = 1.0f32;
        for emb in &prof.sample_embeddings {
            let s = cosine_similarity(emb, &prof.anchor_centroid);
            if s < min_sim {
                min_sim = s;
            }
        }
        self.last_enroll_consistency = Some(min_sim);

        self.save_profile(&prof)?;
        self.profile = Some(prof.clone());
        Ok(prof)
    }

    fn save_profile(&self, prof: &OwnerVoiceProfile) -> Result<(), String> {
        if let Some(parent) = self.profile_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let json = serde_json::to_string_pretty(prof)
            .map_err(|e| format!("Lỗi tuần tự hóa hồ sơ giọng: {}", e))?;
        let tmp = self.profile_path.with_extension("json.tmp");
        std::fs::write(&tmp, json).map_err(|e| format!("Lỗi ghi hồ sơ giọng: {}", e))?;
        std::fs::rename(&tmp, &self.profile_path)
            .map_err(|e| format!("Lỗi lưu hồ sơ giọng: {}", e))?;
        Ok(())
    }

    pub fn reset_profile(&mut self) -> Result<bool, String> {
        self.profile = None;
        self.last_enroll_consistency = None;
        if self.profile_path.exists() {
            std::fs::remove_file(&self.profile_path)
                .map_err(|e| format!("Không thể xóa hồ sơ giọng: {}", e))?;
            return Ok(true);
        }
        Ok(false)
    }

    pub fn status_summary(&self) -> String {
        format_profile_status(self.profile.as_ref(), self.embedder.is_some())
    }

    pub fn score_embedding(&self, emb: &[f32]) -> Option<f32> {
        let prof = self.profile.as_ref()?;
        let s_adapt = cosine_similarity(emb, &prof.adaptive_centroid);
        let s_anchor = cosine_similarity(emb, &prof.anchor_centroid);
        Some(0.75 * s_adapt + 0.25 * s_anchor)
    }

    pub fn verify_embedding(
        &mut self,
        emb: &[f32],
        strict_sensitive: bool,
        allow_adapt: bool,
    ) -> VerifyOutcome {
        self.verify_embedding_with_context(emb, strict_sensitive, allow_adapt, None)
    }

    pub fn verify_embedding_with_context(
        &mut self,
        emb: &[f32],
        speech_mode: bool,
        allow_adapt: bool,
        stage1_score: Option<f32>,
    ) -> VerifyOutcome {
        self.verify_embedding_with_details(emb, speech_mode, allow_adapt, stage1_score, 0, false)
    }

    pub fn verify_embedding_with_details(
        &mut self,
        emb: &[f32],
        speech_mode: bool,
        allow_adapt: bool,
        stage1_score: Option<f32>,
        voiced_len: usize,
        is_one_breath: bool,
    ) -> VerifyOutcome {
        let Some(prof) = self.profile.as_mut() else {
            return VerifyOutcome::NotEnrolled;
        };
        if !prof.enabled {
            return VerifyOutcome::NotEnrolled;
        }

        let env_thr = std::env::var("AI_ASSISTANT_OWNER_THRESHOLD")
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .map(|v| v.clamp(0.25, 0.90));
        let base_thr = env_thr.unwrap_or(prof.verify_threshold);

        let s_adapt = cosine_similarity(emb, &prof.adaptive_centroid);
        let s_anchor = cosine_similarity(emb, &prof.anchor_centroid);
        let s_wake = 0.75 * s_adapt + 0.25 * s_anchor;
        let best_sample = prof
            .sample_embeddings
            .iter()
            .map(|s| cosine_similarity(emb, s))
            .fold(s_wake, f32::max);
        let wake_ref = s_wake.max(0.92 * best_sample);

        let (score, thr) = if speech_mode {
            let has_speech_model = prof.speech_centroid.is_some() && prof.speech_updates >= 1;
            let combined = if let Some(ref sc) = prof.speech_centroid {
                let s_speech = cosine_similarity(emb, sc);
                (0.70 * s_speech + 0.30 * wake_ref).max(wake_ref)
            } else {
                wake_ref
            };

            let target_thr = if let Some(env) = env_thr {
                (env - 0.08).max(0.28)
            } else if is_one_breath && stage1_score.unwrap_or(0.0) >= base_thr {
                DEFAULT_ONE_BREATH_FLOOR
            } else if voiced_len > 0 && voiced_len < 16000 {
                // Câu ngắn dưới 1 giây ("bye", "tạm biệt", "cảm ơn", lệnh ngắn 1-2 từ)
                if stage1_score.unwrap_or(0.0) >= base_thr {
                    0.30
                } else {
                    DEFAULT_SHORT_SPEECH_THR
                }
            } else if has_speech_model {
                DEFAULT_MATCHED_SENSITIVE_THR
            } else if stage1_score.unwrap_or(0.0) >= 0.55 {
                DEFAULT_CROSS_PHRASE_SENSITIVE_THR
            } else {
                DEFAULT_MANUAL_CROSS_PHRASE_THR
            };
            (combined, target_thr)
        } else {
            (wake_ref, base_thr)
        };

        if score < thr {
            return VerifyOutcome::Rejected {
                score,
                threshold: thr,
            };
        }

        let mut adapted = false;
        if allow_adapt && !speech_mode && score >= base_thr + ADAPTIVE_MIN_MARGIN {
            let mut candidate = vec![0.0f32; prof.adaptive_centroid.len()];
            for ((dst, &old), &new_x) in candidate
                .iter_mut()
                .zip(prof.adaptive_centroid.iter())
                .zip(emb.iter())
            {
                *dst = (1.0 - ADAPTIVE_EMA_ALPHA) * old + ADAPTIVE_EMA_ALPHA * new_x;
            }
            l2_normalize(&mut candidate);
            // Neo an toàn để adaptive centroid không bao giờ trôi xa khỏi 5 mẫu đăng ký gốc
            if cosine_similarity(&candidate, &prof.anchor_centroid) >= ADAPTIVE_ANCHOR_FLOOR {
                prof.adaptive_centroid = candidate;
                prof.adaptive_updates = prof.adaptive_updates.saturating_add(1);
                prof.updated_at = chrono::Local::now().to_rfc3339();
                adapted = true;
            }
        }

        if adapted && prof.adaptive_updates % 5 == 0 {
            let prof_clone = prof.clone();
            let _ = self.save_profile(&prof_clone);
        }

        VerifyOutcome::Accepted {
            score,
            threshold: thr,
            adapted,
        }
    }

    pub fn verify_samples_f32(
        &mut self,
        samples_16k: &[f32],
        strict_sensitive: bool,
        allow_adapt: bool,
    ) -> VerifyOutcome {
        if !self.is_enrolled_active() {
            return VerifyOutcome::NotEnrolled;
        }
        let emb = match self.extract_embedding(samples_16k) {
            Ok(e) => e,
            Err(e) => return VerifyOutcome::AudioError(e),
        };
        self.verify_embedding(&emb, strict_sensitive, allow_adapt)
    }

    pub fn verify_samples_i16(
        &mut self,
        samples_i16: &[i16],
        strict_sensitive: bool,
    ) -> VerifyOutcome {
        self.verify_samples_i16_with_vad(samples_i16, None, strict_sensitive, None)
    }

    /// Xác thực trực tiếp trên đoạn âm thanh 16kHz f32 đã được lọc Silero VAD sẵn.
    pub fn verify_voiced_f32(
        &mut self,
        voiced_16k: &[f32],
        speech_mode: bool,
        stage1_score: Option<f32>,
    ) -> VerifyOutcome {
        self.verify_voiced_f32_with_mode(voiced_16k, speech_mode, stage1_score, false)
    }

    /// Xác thực trực tiếp trên đoạn voiced 16kHz f32 kèm thông tin độ dài & ngữ cảnh One-Breath.
    pub fn verify_voiced_f32_with_mode(
        &mut self,
        voiced_16k: &[f32],
        speech_mode: bool,
        stage1_score: Option<f32>,
        is_one_breath: bool,
    ) -> VerifyOutcome {
        if !self.is_enrolled_active() {
            return VerifyOutcome::NotEnrolled;
        }
        let emb = match self.extract_embedding(voiced_16k) {
            Ok(v) => v,
            Err(err) => return VerifyOutcome::AudioError(err),
        };
        self.verify_embedding_with_details(
            &emb,
            speech_mode,
            false,
            stage1_score,
            voiced_16k.len(),
            is_one_breath,
        )
    }

    pub fn verify_samples_i16_with_vad(
        &mut self,
        samples_i16: &[i16],
        vad: Option<&mut SileroVad>,
        strict_sensitive: bool,
        stage1_score: Option<f32>,
    ) -> VerifyOutcome {
        if !self.is_enrolled_active() {
            return VerifyOutcome::NotEnrolled;
        }
        let voiced = extract_voiced_speech_i16(samples_i16, vad);
        self.verify_voiced_f32(&voiced, strict_sensitive, stage1_score)
    }

    /// Tự động học thêm vector câu nói tiếng Việt tự nhiên của chủ nhân từ đoạn voiced 16kHz f32
    /// sau khi Tầng 1 ("Alexa") đã xác thực tin cậy (`stage1_score >= 0.48`).
    pub fn learn_owner_speech_f32(&mut self, voiced_16k: &[f32], stage1_score: f32) {
        if stage1_score < 0.48 || !self.is_enrolled_active() {
            return;
        }
        if voiced_16k.len() < 11200 {
            return;
        }
        let Ok(emb) = self.extract_embedding(voiced_16k) else {
            return;
        };
        let Some(prof) = self.profile.as_mut() else {
            return;
        };
        if cosine_similarity(&emb, &prof.anchor_centroid) < 0.32 {
            return;
        }

        match prof.speech_centroid.as_mut() {
            Some(sc) => {
                for (dst, &new_x) in sc.iter_mut().zip(emb.iter()) {
                    *dst = 0.85 * *dst + 0.15 * new_x;
                }
                l2_normalize(sc);
            }
            None => {
                prof.speech_centroid = Some(emb);
            }
        }
        prof.speech_updates = prof.speech_updates.saturating_add(1);
        prof.updated_at = chrono::Local::now().to_rfc3339();
        let prof_clone = prof.clone();
        let _ = self.save_profile(&prof_clone);
    }

    /// Tự động học thêm vector câu nói tiếng Việt tự nhiên của chủ nhân
    /// sau khi Tầng 1 ("Alexa") đã xác thực tin cậy (`stage1_score >= 0.48`).
    pub fn learn_owner_speech_i16(
        &mut self,
        samples_i16: &[i16],
        vad: Option<&mut SileroVad>,
        stage1_score: f32,
    ) {
        if stage1_score < 0.48 || !self.is_enrolled_active() {
            return;
        }
        let voiced = extract_voiced_speech_i16(samples_i16, vad);
        self.learn_owner_speech_f32(&voiced, stage1_score);
    }
}

pub type SharedOwnerVoice = Arc<Mutex<OwnerVoiceManager>>;

/// Đọc tệp WAV PCM 16-bit mono/stereo và chuẩn hóa về 16kHz f32 [-1.0, 1.0].
pub fn load_wav_16k_f32(path: &Path) -> Result<Vec<f32>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Không đọc được WAV {:?}: {}", path, e))?;
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("Định dạng WAV không hợp lệ".to_string());
    }

    let mut pos = 12usize;
    let mut channels = 1u16;
    let mut sample_rate = 16000u32;
    let mut bits_per_sample = 16u16;
    let mut data_slice: Option<&[u8]> = None;

    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let sz = u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]]) as usize;
        pos += 8;
        if pos + sz > bytes.len() {
            break;
        }
        if id == b"fmt " && sz >= 16 {
            channels = u16::from_le_bytes([bytes[pos + 2], bytes[pos + 3]]);
            sample_rate = u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]]);
            bits_per_sample = u16::from_le_bytes([bytes[pos + 14], bytes[pos + 15]]);
        } else if id == b"data" {
            data_slice = Some(&bytes[pos..pos + sz]);
            break;
        }
        pos += sz + (sz % 2);
    }

    let raw = data_slice.ok_or_else(|| "Thiếu chunk data trong WAV".to_string())?;
    if bits_per_sample != 16 {
        return Err(format!("Chỉ hỗ trợ PCM 16-bit (nhận {} bit)", bits_per_sample));
    }

    let ch = channels.max(1) as usize;
    let mut mono = Vec::with_capacity(raw.len() / (2 * ch));
    for frame in raw.chunks_exact(2 * ch) {
        let s = i16::from_le_bytes([frame[0], frame[1]]) as f32 / 32768.0;
        mono.push(s);
    }

    if sample_rate == 16000 {
        return Ok(mono);
    }

    // Resample tuyến tính đơn giản về 16kHz nếu file test có sample rate khác
    let ratio = sample_rate as f64 / 16000.0;
    let out_len = (mono.len() as f64 / ratio) as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = i as f64 * ratio;
        let idx = src_pos.floor() as usize;
        let frac = (src_pos - idx as f64) as f32;
        let s0 = mono.get(idx).copied().unwrap_or(0.0);
        let s1 = mono.get(idx + 1).copied().unwrap_or(s0);
        out.push(s0 + (s1 - s0) * frac);
    }
    Ok(out)
}

pub fn save_temp_wav_16k(samples: &[f32], path: &Path) -> Result<(), String> {
    let i16_samples: Vec<i16> = samples
        .iter()
        .map(|&s| (s * 32767.0).clamp(-32768.0, 32767.0) as i16)
        .collect();
    AudioRecorder::save_wav(&i16_samples, path, 16000)
        .map_err(|e| format!("Không lưu được WAV: {}", e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_kaldi_fbank_shape_and_zero_mean() {
        let sr = 16000usize;
        let samples: Vec<f32> = (0..sr)
            .map(|i| 0.2 * (2.0 * std::f32::consts::PI * 220.0 * i as f32 / sr as f32).sin())
            .collect();
        let (frames, feat) = extract_kaldi_fbank_80(&samples);
        assert_eq!(frames, 100);
        assert_eq!(feat.len(), 100 * 80);

        // Global-mean normalization -> mean of each mel bin across time ~ 0.0
        for bin in 0..80 {
            let sum: f32 = (0..frames).map(|f| feat[f * 80 + bin]).sum();
            assert!((sum / frames as f32).abs() < 1e-4, "bin {} mean={}", bin, sum / frames as f32);
        }
    }

    #[test]
    fn test_adaptive_centroid_drift_guard_and_enrollment() {
        let tmp = std::env::temp_dir().join("voice_ai_test_owner_voice.json");
        let _ = std::fs::remove_file(&tmp);

        let mut mgr = OwnerVoiceManager::load_with_path(tmp.clone(), None);
        let mut base = vec![0.0f32; 192];
        base[0] = 1.0;
        let mut s2 = base.clone();
        s2[1] = 0.1;
        l2_normalize(&mut s2);

        mgr.enroll_embeddings(vec![base.clone(), s2.clone(), base.clone(), s2, base.clone()])
            .expect("enroll");
        assert!(mgr.has_saved_profile());

        // Bật thủ công cho test không cần model file
        mgr.profile.as_mut().unwrap().enabled = true;

        // Thử giọng trùng khít -> chấp nhận và tự thích nghi
        let res_ok = mgr.verify_embedding(&base, false, true);
        match res_ok {
            VerifyOutcome::Accepted { score, adapted, .. } => {
                assert!(score > 0.95);
                assert!(adapted);
            }
            other => panic!("Expected Accepted, got {:?}", other),
        }

        // Giọng người lạ (orthogonal) -> bị từ chối ở cả thường lẫn nhạy cảm
        let mut stranger = vec![0.0f32; 192];
        stranger[5] = 1.0;
        assert!(matches!(
            mgr.verify_embedding(&stranger, false, true),
            VerifyOutcome::Rejected { .. }
        ));

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn test_real_onnx_cross_speaker_calibration() {
        let Some(mut embedder) = SpeakerEmbedder::load_default() else {
            return;
        };
        let test_dir = Path::new("/tmp/sv_test");
        if !test_dir.join("fangjun-sr-1.wav").exists() {
            return;
        }

        let fj1 = load_wav_16k_f32(&test_dir.join("fangjun-sr-1.wav")).unwrap();
        let fj_test = load_wav_16k_f32(&test_dir.join("fangjun-test-sr-1.wav")).unwrap();
        let lj1 = load_wav_16k_f32(&test_dir.join("leijun-sr-1.wav")).unwrap();
        let lj_test = load_wav_16k_f32(&test_dir.join("leijun-test-sr-1.wav")).unwrap();

        let e_fj1 = embedder.extract_embedding(&fj1).unwrap();
        let e_fj_short = embedder
            .extract_embedding(&fj1[..11200.min(fj1.len())])
            .unwrap();
        let e_fj_t = embedder.extract_embedding(&fj_test).unwrap();
        let e_lj1 = embedder.extract_embedding(&lj1).unwrap();
        let e_lj_t = embedder.extract_embedding(&lj_test).unwrap();

        let same_fj = cosine_similarity(&e_fj1, &e_fj_t);
        let short_fj = cosine_similarity(&e_fj_short, &e_fj_t);
        let same_lj = cosine_similarity(&e_lj1, &e_lj_t);
        let diff_1 = cosine_similarity(&e_fj1, &e_lj1);
        let diff_2 = cosine_similarity(&e_fj_t, &e_lj_t);

        println!(
            "CALIBRATION: same_fj={:.3}, short_fj(0.7s)={:.3}, same_lj={:.3}, diff_fj_lj={:.3}/{:.3}",
            same_fj, short_fj, same_lj, diff_1, diff_2
        );

        assert!(same_fj > 0.65, "same_fj={}", same_fj);
        assert!(same_lj > 0.65, "same_lj={}", same_lj);
        assert!(diff_1 < 0.35, "diff_1={}", diff_1);
        assert!(diff_2 < 0.35, "diff_2={}", diff_2);
        assert!(same_fj > diff_1 + 0.30);
    }

    #[test]
    fn test_quality_guards_and_onnx_embedder_output() {
        assert!(evaluate_sample_quality(&vec![0.05; 1000]).is_err());
        assert!(evaluate_sample_quality(&vec![0.0005; 8000]).is_err());
        assert!(evaluate_sample_quality(&vec![1.0; 8000]).is_err());
        assert!(evaluate_sample_quality(&vec![0.05; 8000]).is_ok());

        let mut frames = Vec::new();
        for i in 0..40 {
            let amp = if (15..25).contains(&i) { 0.08 } else { 0.001 };
            let vad = if (15..25).contains(&i) { 0.9 } else { 0.01 };
            frames.push(([amp; 512], vad));
        }
        let clipped = extract_active_speech_from_frames(&frames);
        assert!(clipped.len() >= 18 * 512 && clipped.len() < 30 * 512);

        if let Some(mut embedder) = SpeakerEmbedder::load_default() {
            let synth: Vec<f32> = (0..12800)
                .map(|i| {
                    0.15 * (2.0 * std::f32::consts::PI * 165.0 * i as f32 / 16000.0).sin()
                        + 0.08 * (2.0 * std::f32::consts::PI * 330.0 * i as f32 / 16000.0).sin()
                })
                .collect();
            let emb = embedder.extract_embedding(&synth).expect("ONNX embedding");
            assert_eq!(emb.len(), 192);
            let norm: f32 = emb.iter().map(|x| x * x).sum::<f32>().sqrt();
            assert!((norm - 1.0).abs() < 1e-4, "norm={}", norm);
        }
    }

    #[test]
    fn test_v1_profile_migration_cross_phrase_and_speech_centroid() {
        let tmp = std::env::temp_dir().join("voice_ai_test_v1_migration.json");
        let _ = std::fs::remove_file(&tmp);

        let mut base = vec![0.0f32; 192];
        base[0] = 1.0;

        let v1 = serde_json::json!({
            "version": 1,
            "model_id": "campplus_sv_zh_en_16k",
            "enabled": true,
            "verify_threshold": 0.52,
            "sensitive_threshold": 0.58,
            "sample_embeddings": [base.clone()],
            "anchor_centroid": base.clone(),
            "adaptive_centroid": base.clone(),
            "adaptive_updates": 2,
            "updated_at": "2026-12-01T00:00:00+07:00"
        });
        std::fs::write(&tmp, serde_json::to_string_pretty(&v1).unwrap()).unwrap();

        let mut mgr = OwnerVoiceManager::load_with_path(tmp.clone(), None);
        let prof = mgr.profile.as_ref().expect("migrated profile");
        assert_eq!(prof.version, CURRENT_PROFILE_VERSION);
        assert!((prof.verify_threshold - DEFAULT_VERIFY_THRESHOLD).abs() < 1e-6);
        assert!((prof.sensitive_threshold - DEFAULT_MATCHED_SENSITIVE_THR).abs() < 1e-6);
        assert_eq!(prof.speech_updates, 0);
        assert!(prof.speech_centroid.is_none());

        // Câu lệnh tiếng Việt chéo ngữ âm (~0.48 so với mẫu "Alexa"):
        // Phải được chấp nhận cả khi có Tầng 1 mạnh (>= 0.60) lẫn kích hoạt thủ công (None)
        let mut vn_owner = vec![0.0f32; 192];
        vn_owner[0] = 0.48;
        vn_owner[1] = (1.0f32 - 0.48 * 0.48).sqrt();
        assert!(matches!(
            mgr.verify_embedding_with_context(&vn_owner, true, false, Some(0.68)),
            VerifyOutcome::Accepted { .. }
        ));
        assert!(matches!(
            mgr.verify_embedding_with_context(&vn_owner, true, false, None),
            VerifyOutcome::Accepted { .. }
        ));

        // Giọng người lạ (~0.25) vẫn bị chặn
        let mut stranger = vec![0.0f32; 192];
        stranger[0] = 0.25;
        stranger[2] = (1.0f32 - 0.25 * 0.25).sqrt();
        assert!(matches!(
            mgr.verify_embedding_with_context(&stranger, true, false, Some(0.68)),
            VerifyOutcome::Rejected { .. }
        ));

        // Khi đã có speech_centroid của câu nói tiếng Việt, dùng ngưỡng matched thống nhất (0.46)
        {
            let p = mgr.profile.as_mut().unwrap();
            p.speech_centroid = Some(vn_owner.clone());
            p.speech_updates = 1;
        }
        assert!(matches!(
            mgr.verify_embedding_with_context(&vn_owner, true, false, None),
            VerifyOutcome::Accepted { threshold, .. } if (threshold - DEFAULT_MATCHED_SENSITIVE_THR).abs() < 1e-5
        ));
        assert!(matches!(
            mgr.verify_embedding_with_context(&stranger, true, false, None),
            VerifyOutcome::Rejected { .. }
        ));

        // Câu ngắn dưới 1.0s ("bye", "tạm biệt") phải pass nhẹ nhàng, còn người lạ (0.25) bị chặn
        assert!(matches!(
            mgr.verify_embedding_with_details(&stranger, true, false, None, 10000, false),
            VerifyOutcome::Rejected { .. }
        ));
        let mut short_owner = vec![0.0f32; 192];
        short_owner[0] = 0.36;
        short_owner[1] = (1.0f32 - 0.36 * 0.36).sqrt();
        assert!(matches!(
            mgr.verify_embedding_with_details(&short_owner, true, false, None, 10000, false),
            VerifyOutcome::Accepted { threshold, .. } if (threshold - DEFAULT_SHORT_SPEECH_THR).abs() < 1e-5
        ));
        assert!(matches!(
            mgr.verify_embedding_with_details(&stranger, true, false, Some(0.55), 8000, true),
            VerifyOutcome::Rejected { .. }
        ));

        // Fail-closed khi chưa có hồ sơ hoặc âm thanh lỗi
        assert!(!VerifyOutcome::NotEnrolled.is_owner_verified());
        assert!(!VerifyOutcome::AudioError("too short".into()).is_owner_verified());
        assert!(
            VerifyOutcome::Accepted {
                score: 0.7,
                threshold: 0.46,
                adapted: false
            }
            .is_owner_verified()
        );

        let _ = std::fs::remove_file(&tmp);
    }
}
