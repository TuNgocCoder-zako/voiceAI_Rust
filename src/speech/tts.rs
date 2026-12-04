use crate::core::state::StateManager;
use crate::speech::sanitize::sanitize_text_for_voice;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, LazyLock, RwLock};
use std::time::Duration;

const DEFAULT_VOICE_ID: &str = "ngoc_lan";
const DEFAULT_SPEED: f32 = 1.15;
const MIN_SPEED: f32 = 0.75;
const MAX_SPEED: f32 = 1.50;
const CRISP_SENTENCE_SILENCE_SECS: f32 = 0.12;
const V3_MODEL_FILE: &str = "vi_VN-csa-voice-piper-v3-medium.onnx";
const LEGACY_FEMALE_FILE: &str = "vi_VN-giong_nu_pho_thong-medium.onnx";
const LEGACY_MALE_FILE: &str = "vi_VN-thanh_nien_tu_tin-medium.onnx";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VoicePrefs {
    pub voice_id: String,
    pub speed: f32,
}

impl Default for VoicePrefs {
    fn default() -> Self {
        Self {
            voice_id: DEFAULT_VOICE_ID.to_string(),
            speed: DEFAULT_SPEED,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct VoiceProfile {
    pub id: &'static str,
    pub display_name: &'static str,
    pub gender: &'static str,
    pub region_note: &'static str,
    pub model_filename: &'static str,
    pub speaker_id: Option<u32>,
    pub sample_rate: u32,
    pub base_length_scale: f32,
    pub noise_scale: f32,
    pub noise_w: f32,
}

pub const VOICE_PROFILES: &[VoiceProfile] = &[
    VoiceProfile {
        id: "ngoc_lan",
        display_name: "Ngọc Lan",
        gender: "Nữ",
        region_note: "miền Bắc ấm áp, tự nhiên",
        model_filename: V3_MODEL_FILE,
        speaker_id: Some(0),
        sample_rate: 22050,
        base_length_scale: 0.98,
        noise_scale: 0.65,
        noise_w: 0.75,
    },
    VoiceProfile {
        id: "minh_anh",
        display_name: "Minh Anh",
        gender: "Nữ",
        region_note: "miền Bắc rõ ràng, dứt khoát",
        model_filename: V3_MODEL_FILE,
        speaker_id: Some(1),
        sample_rate: 22050,
        base_length_scale: 0.98,
        noise_scale: 0.65,
        noise_w: 0.75,
    },
    VoiceProfile {
        id: "quang_huy",
        display_name: "Quang Huy",
        gender: "Nam",
        region_note: "miền Bắc nhẹ nhàng, tự nhiên",
        model_filename: V3_MODEL_FILE,
        speaker_id: Some(2),
        sample_rate: 22050,
        base_length_scale: 0.98,
        noise_scale: 0.65,
        noise_w: 0.75,
    },
    VoiceProfile {
        id: "thu_ha",
        display_name: "Thu Hà",
        gender: "Nữ",
        region_note: "miền Bắc thân thiện",
        model_filename: V3_MODEL_FILE,
        speaker_id: Some(3),
        sample_rate: 22050,
        base_length_scale: 0.98,
        noise_scale: 0.65,
        noise_w: 0.75,
    },
    VoiceProfile {
        id: "yen_nhi",
        display_name: "Yến Nhi",
        gender: "Nữ",
        region_note: "miền Nam ngọt ngào",
        model_filename: V3_MODEL_FILE,
        speaker_id: Some(4),
        sample_rate: 22050,
        base_length_scale: 0.98,
        noise_scale: 0.65,
        noise_w: 0.75,
    },
    VoiceProfile {
        id: "thanh_nien",
        display_name: "Thanh Niên Tự Tin",
        gender: "Nam",
        region_note: "trầm khỏe, dứt khoát",
        model_filename: LEGACY_MALE_FILE,
        speaker_id: None,
        sample_rate: 22050,
        base_length_scale: 1.0,
        noise_scale: 0.667,
        noise_w: 0.80,
    },
    VoiceProfile {
        id: "nu_pho_thong",
        display_name: "Nữ Phổ Thông",
        gender: "Nữ",
        region_note: "giọng cũ chuẩn",
        model_filename: LEGACY_FEMALE_FILE,
        speaker_id: None,
        sample_rate: 22050,
        base_length_scale: 1.0,
        noise_scale: 0.667,
        noise_w: 0.80,
    },
];

static GLOBAL_VOICE_PREFS: LazyLock<RwLock<VoicePrefs>> =
    LazyLock::new(|| RwLock::new(load_voice_prefs()));

fn voice_prefs_path() -> PathBuf {
    let dir = dirs::data_local_dir()
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".local/share"))
        .join("voice-ai");
    let _ = std::fs::create_dir_all(&dir);
    dir.join("voice_prefs.json")
}

fn load_voice_prefs() -> VoicePrefs {
    let path = voice_prefs_path();
    let mut prefs: VoicePrefs = if path.exists() {
        std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    } else {
        VoicePrefs::default()
    };

    if let Ok(env_voice) = std::env::var("AI_ASSISTANT_VOICE") {
        let trimmed = env_voice.trim().to_lowercase();
        if VOICE_PROFILES.iter().any(|p| p.id == trimmed) {
            prefs.voice_id = trimmed;
        }
    }
    prefs.speed = prefs.speed.clamp(MIN_SPEED, MAX_SPEED);
    prefs
}

fn save_voice_prefs(prefs: &VoicePrefs) {
    let path = voice_prefs_path();
    if let Ok(json) = serde_json::to_string_pretty(prefs) {
        let _ = std::fs::write(path, json);
    }
}

fn resolve_model_file(filename: &str) -> Option<PathBuf> {
    let home = dirs::home_dir().unwrap_or_default();
    let base_dir = std::env::current_dir().unwrap_or_default();
    let candidates = [
        base_dir.join("models/piper").join(filename),
        home.join("Projects/rust/voice-ai/models/piper").join(filename),
        home.join(".local/share/voice-ai/models/piper").join(filename),
        PathBuf::from("/usr/share/voice-ai/models/piper").join(filename),
        home.join("Projects/python/voice-ai/models/piper").join(filename),
    ];
    candidates.into_iter().find(|p| p.exists())
}

pub fn available_voice_profiles() -> Vec<&'static VoiceProfile> {
    VOICE_PROFILES
        .iter()
        .filter(|p| resolve_model_file(p.model_filename).is_some())
        .collect()
}

fn find_profile_by_id(id: &str) -> Option<&'static VoiceProfile> {
    VOICE_PROFILES.iter().find(|p| p.id == id)
}

pub fn active_profile_and_speed() -> (&'static VoiceProfile, f32) {
    let prefs = GLOBAL_VOICE_PREFS.read().unwrap().clone();
    let avail = available_voice_profiles();
    let profile = avail
        .iter()
        .copied()
        .find(|p| p.id == prefs.voice_id)
        .or_else(|| avail.first().copied())
        .unwrap_or(&VOICE_PROFILES[0]);
    (profile, prefs.speed.clamp(MIN_SPEED, MAX_SPEED))
}

fn match_voice_profile_query<'a>(
    query: &str,
    avail: &[&'a VoiceProfile],
) -> Option<&'a VoiceProfile> {
    let q = query.trim().to_lowercase();
    if let Some(&exact) = avail.iter().find(|p| p.id.eq_ignore_ascii_case(&q)) {
        return Some(exact);
    }
    let direct_id = if q.contains("ngọc lan") || q.contains("ngoc_lan") || q.contains("mặc định")
    {
        Some("ngoc_lan")
    } else if q.contains("minh anh") || q.contains("minh_anh") {
        Some("minh_anh")
    } else if q.contains("quang huy") || q.contains("quang_huy") {
        Some("quang_huy")
    } else if q.contains("thu hà") || q.contains("thu ha") || q.contains("thu_ha") {
        Some("thu_ha")
    } else if q.contains("yến nhi")
        || q.contains("yen nhi")
        || q.contains("yen_nhi")
        || q.contains("miền nam")
        || q.contains("giọng nam bộ")
    {
        Some("yen_nhi")
    } else if q.contains("thanh niên") || q.contains("thanh_nien") || q.contains("trầm") {
        Some("thanh_nien")
    } else if q.contains("phổ thông") || q.contains("pho_thong") || q.contains("giọng cũ") {
        Some("nu_pho_thong")
    } else if q.contains("giọng nam") || q == "nam" {
        Some("quang_huy")
    } else if q.contains("giọng nữ") || q == "nữ" {
        Some("ngoc_lan")
    } else {
        None
    };

    if let Some(id) = direct_id {
        if let Some(&prof) = avail.iter().find(|p| p.id == id) {
            return Some(prof);
        }
        // Fallback nếu bản v3 chưa tải: dùng giọng nam/nữ cũ có sẵn
        if id == "quang_huy" {
            return avail.iter().copied().find(|p| p.gender == "Nam");
        }
        if id == "ngoc_lan" {
            return avail.iter().copied().find(|p| p.gender == "Nữ");
        }
    }
    None
}

pub fn set_voice_by_query(query: &str) -> Result<String, String> {
    let avail = available_voice_profiles();
    if avail.is_empty() {
        return Err("Chưa tìm thấy mô hình giọng nói Piper trong thư mục models/piper.".to_string());
    }

    let picked = if let Some(prof) = match_voice_profile_query(query, &avail) {
        prof
    } else {
        // Xoay vòng sang giọng tiếp theo nếu người dùng nói chung chung ("đổi giọng khác")
        let cur_id = GLOBAL_VOICE_PREFS.read().unwrap().voice_id.clone();
        let idx = avail
            .iter()
            .position(|p| p.id == cur_id)
            .map(|i| (i + 1) % avail.len())
            .unwrap_or(0);
        avail[idx]
    };

    let speed = {
        let mut guard = GLOBAL_VOICE_PREFS.write().unwrap();
        guard.voice_id = picked.id.to_string();
        save_voice_prefs(&guard);
        guard.speed
    };

    Ok(format!(
        "Đã chuyển sang giọng {} ({}, {}) với tốc độ {:.2} lần.",
        picked.display_name, picked.gender, picked.region_note, speed
    ))
}

pub fn adjust_voice_speed(delta: f32) -> String {
    let (next_speed, voice_name) = {
        let mut guard = GLOBAL_VOICE_PREFS.write().unwrap();
        guard.speed = (guard.speed + delta).clamp(MIN_SPEED, MAX_SPEED);
        save_voice_prefs(&guard);
        let name = find_profile_by_id(&guard.voice_id)
            .map(|p| p.display_name)
            .unwrap_or("mặc định");
        (guard.speed, name)
    };
    let dir_label = if delta >= 0.0 { "tăng" } else { "giảm" };
    format!(
        "Đã {} tốc độ đọc của giọng {} lên mức {:.2} lần.",
        dir_label, voice_name, next_speed
    )
}

pub fn set_voice_speed(target_speed: f32) -> String {
    let (next_speed, voice_name) = {
        let mut guard = GLOBAL_VOICE_PREFS.write().unwrap();
        guard.speed = target_speed.clamp(MIN_SPEED, MAX_SPEED);
        save_voice_prefs(&guard);
        let name = find_profile_by_id(&guard.voice_id)
            .map(|p| p.display_name)
            .unwrap_or("mặc định");
        (guard.speed, name)
    };
    format!(
        "Đã đặt tốc độ đọc của giọng {} ở mức {:.2} lần.",
        voice_name, next_speed
    )
}

pub fn list_available_voices_summary() -> String {
    let avail = available_voice_profiles();
    if avail.is_empty() {
        return "Hiện không tìm thấy tệp mô hình giọng nói nào trong models/piper.".to_string();
    }
    let (active, speed) = active_profile_and_speed();
    let lines: Vec<String> = avail
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mark = if p.id == active.id { " (đang dùng)" } else { "" };
            format!(
                "{}. {} - {}, {}{}",
                i + 1,
                p.display_name,
                p.gender,
                p.region_note,
                mark
            )
        })
        .collect();
    format!(
        "Hiện tại tôi đang dùng giọng {} ({}) ở tốc độ {:.2} lần.\nCác giọng offline sẵn có:\n{}",
        active.display_name,
        active.gender,
        speed,
        lines.join("\n")
    )
}

fn kill_and_reap(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

pub struct PiperTts {
    override_model_path: Option<PathBuf>,
    espeak_data: PathBuf,
    piper_bin: PathBuf,
    is_speaking: Arc<AtomicBool>,
}

impl PiperTts {
    pub fn new() -> Self {
        let home = dirs::home_dir().unwrap_or_default();
        let override_model_path = std::env::var("AI_ASSISTANT_PIPER_MODEL")
            .ok()
            .map(PathBuf::from)
            .filter(|p| p.exists());

        let espeak_data = [
            home.join(".local/lib/piper/espeak-ng-data"),
            PathBuf::from("/usr/lib/voice-ai/piper/espeak-ng-data"),
            PathBuf::from("/usr/share/voice-ai/piper/espeak-ng-data"),
        ]
        .into_iter()
        .find(|p| p.exists())
        .unwrap_or_else(|| home.join(".local/lib/piper/espeak-ng-data"));
        let piper_bin = [
            home.join(".local/bin/piper"),
            PathBuf::from("/usr/lib/voice-ai/piper/piper"),
            PathBuf::from("/usr/bin/piper"),
        ]
        .into_iter()
        .find(|p| p.exists())
        .unwrap_or_else(|| home.join(".local/bin/piper"));

        Self {
            override_model_path,
            espeak_data,
            piper_bin,
            is_speaking: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn with_voice_path<P: AsRef<Path>>(mut self, path: P) -> Self {
        self.override_model_path = Some(path.as_ref().to_path_buf());
        self
    }

    fn resolve_runtime_model(&self) -> (PathBuf, Option<u32>, u32, f32, f32, f32) {
        if let Some(ref custom) = self.override_model_path {
            let speed = GLOBAL_VOICE_PREFS.read().unwrap().speed.clamp(MIN_SPEED, MAX_SPEED);
            return (
                custom.clone(),
                None,
                22050,
                (1.0 / speed).clamp(0.55, 1.45),
                0.667,
                0.80,
            );
        }

        let (profile, speed) = active_profile_and_speed();
        let model_path = resolve_model_file(profile.model_filename).unwrap_or_else(|| {
            std::env::current_dir()
                .unwrap_or_default()
                .join("models/piper")
                .join(profile.model_filename)
        });
        let length_scale = (profile.base_length_scale / speed).clamp(0.55, 1.45);
        (
            model_path,
            profile.speaker_id,
            profile.sample_rate,
            length_scale,
            profile.noise_scale,
            profile.noise_w,
        )
    }

    pub fn is_available(&self) -> bool {
        let (model_path, ..) = self.resolve_runtime_model();
        self.piper_bin.exists() && model_path.exists()
    }

    pub fn is_speaking(&self) -> bool {
        self.is_speaking.load(Ordering::SeqCst)
    }

    fn spawn_piper_pipeline(&self) -> Result<(Child, Child, std::process::ChildStdin), String> {
        let (model_path, speaker_id, sample_rate, length_scale, noise_scale, noise_w) =
            self.resolve_runtime_model();
        if !self.piper_bin.exists() || !model_path.exists() {
            return Err(format!(
                "Piper binary hoặc model không tìm thấy: {:?}",
                model_path
            ));
        }

        let mut pw_play = crate::speech::spawn_pw_cat_playback(sample_rate)
            .map_err(|e| format!("Không thể khởi chạy pw-cat: {}", e))?;

        let pw_stdin = pw_play
            .stdin
            .take()
            .ok_or_else(|| "Không lấy được stdin của pw-cat".to_string())?;

        let len_str = format!("{:.3}", length_scale);
        let noise_str = format!("{:.3}", noise_scale);
        let noise_w_str = format!("{:.3}", noise_w);
        let silence_str = format!("{:.2}", CRISP_SENTENCE_SILENCE_SECS);

        let mut piper_cmd = Command::new(&self.piper_bin);
        piper_cmd.args([
            "--model",
            model_path.to_str().unwrap_or_default(),
            "--espeak_data",
            self.espeak_data.to_str().unwrap_or_default(),
            "--output_raw",
            "--length_scale",
            &len_str,
            "--noise_scale",
            &noise_str,
            "--noise_w",
            &noise_w_str,
            "--sentence_silence",
            &silence_str,
        ]);
        if let Some(spk) = speaker_id {
            piper_cmd.args(["--speaker", &spk.to_string()]);
        }

        let mut piper_child = match piper_cmd
            .stdin(Stdio::piped())
            .stdout(pw_stdin)
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                kill_and_reap(&mut pw_play);
                return Err(format!("Không thể khởi chạy piper: {}", e));
            }
        };

        let piper_stdin = piper_child
            .stdin
            .take()
            .ok_or_else(|| "Không lấy được stdin của piper".to_string())?;

        Ok((piper_child, pw_play, piper_stdin))
    }

    /// Đọc văn bản ra loa theo luồng streaming zero-copy (không ghi file tạm ra đĩa).
    /// Hỗ trợ ngắt lời tức thì (Barge-in) nếu StateManager kích hoạt interrupt.
    pub fn speak(&self, text: &str, state_mgr: Option<&StateManager>) -> bool {
        let clean = sanitize_text_for_voice(text);
        if clean.is_empty() {
            return true;
        }

        if !self.is_available() {
            let (m, ..) = self.resolve_runtime_model();
            eprintln!("⚠️ Piper binary hoặc model không tìm thấy: {:?}", m);
            return false;
        }

        self.is_speaking.store(true, Ordering::SeqCst);

        let (mut piper_child, mut pw_play, mut stdin) = match self.spawn_piper_pipeline() {
            Ok(p) => p,
            Err(e) => {
                eprintln!("{}", e);
                self.is_speaking.store(false, Ordering::SeqCst);
                return false;
            }
        };

        let _ = writeln!(stdin, "{}", clean);
        drop(stdin);

        let res = wait_with_interrupt(&mut piper_child, &mut pw_play, state_mgr);
        self.is_speaking.store(false, Ordering::SeqCst);
        res
    }

    /// Đọc chuỗi câu đến từ kênh streaming qua 1 tiến trình piper + pw-cat duy nhất.
    /// Chỉ khởi chạy tiến trình khi câu hợp lệ đầu tiên tới và hỗ trợ ngắt lời Barge-in tức thì.
    pub fn speak_stream(
        &self,
        rx: Receiver<String>,
        state_mgr: Option<&StateManager>,
    ) -> bool {
        if !self.is_available() {
            let (m, ..) = self.resolve_runtime_model();
            eprintln!("⚠️ Piper binary hoặc model không tìm thấy: {:?}", m);
            return false;
        }

        self.is_speaking.store(true, Ordering::SeqCst);

        let mut active: Option<(Child, Child, std::process::ChildStdin)> = None;
        let mut aborted = false;

        loop {
            if let Some(mgr) = state_mgr {
                if mgr.is_interrupted() {
                    aborted = true;
                    break;
                }
            }

            match rx.recv_timeout(Duration::from_millis(15)) {
                Ok(sentence) => {
                    let clean = sanitize_text_for_voice(&sentence);
                    if clean.is_empty() {
                        continue;
                    }

                    if active.is_none() {
                        match self.spawn_piper_pipeline() {
                            Ok(pipe) => active = Some(pipe),
                            Err(e) => {
                                eprintln!("{}", e);
                                aborted = true;
                                break;
                            }
                        }
                    }

                    if let Some((_, _, ref mut stdin)) = active {
                        if writeln!(stdin, "{}", clean).is_err() || stdin.flush().is_err() {
                            aborted = true;
                            break;
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }

        let res = if let Some((mut piper, mut player, stdin)) = active {
            drop(stdin);
            if aborted {
                kill_and_reap(&mut piper);
                kill_and_reap(&mut player);
                false
            } else {
                wait_with_interrupt(&mut piper, &mut player, state_mgr)
            }
        } else {
            !aborted
        };

        self.is_speaking.store(false, Ordering::SeqCst);
        res
    }
}

fn wait_with_interrupt(
    piper: &mut Child,
    player: &mut Child,
    state_mgr: Option<&StateManager>,
) -> bool {
    let check_interval = std::time::Duration::from_millis(10);

    loop {
        if let Some(mgr) = state_mgr {
            if mgr.is_interrupted() {
                kill_and_reap(piper);
                kill_and_reap(player);
                return false;
            }
        }

        match player.try_wait() {
            Ok(Some(_)) => {
                let _ = piper.wait();
                return true;
            }
            Ok(None) => {
                std::thread::sleep(check_interval);
            }
            Err(_) => {
                kill_and_reap(piper);
                kill_and_reap(player);
                return false;
            }
        }
    }
}

impl Default for PiperTts {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_voice_profile_matching_and_length_scale() {
        let all: Vec<&VoiceProfile> = VOICE_PROFILES.iter().collect();
        assert_eq!(
            match_voice_profile_query("đổi sang giọng nam", &all).unwrap().id,
            "quang_huy"
        );
        assert_eq!(
            match_voice_profile_query("giọng nữ miền nam", &all).unwrap().id,
            "yen_nhi"
        );
        assert_eq!(
            match_voice_profile_query("đổi giọng ngọc lan", &all).unwrap().id,
            "ngoc_lan"
        );
        assert_eq!(
            match_voice_profile_query("giọng thanh niên", &all).unwrap().id,
            "thanh_nien"
        );

        let v3_len = (0.98 / DEFAULT_SPEED).clamp(0.55, 1.45);
        assert!(v3_len < 0.90 && v3_len > 0.80, "v3_len={}", v3_len);
    }
}
