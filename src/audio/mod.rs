pub mod capture;
pub mod oww;
pub mod speaker;
pub mod stt;
pub mod vad;
pub mod wakeword;
pub mod wakeword_engine;

use std::sync::OnceLock;
use ort::environment::Environment;

pub fn get_ort_env() -> Result<&'static Environment, Box<dyn std::error::Error>> {
    static ENV: OnceLock<Environment> = OnceLock::new();
    if let Some(env) = ENV.get() {
        return Ok(env);
    }
    static INIT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = INIT_LOCK.lock().map_err(|e| e.to_string())?;
    if let Some(env) = ENV.get() {
        return Ok(env);
    }
    let env = ort::init()
        .with_name("voice-ai")
        .build()?;
    let _ = ENV.set(env);
    Ok(ENV.get().expect("ENV initialized"))
}

pub use capture::AudioRecorder;
pub use oww::{OpenWakeWordConfig, OpenWakeWordDetector, OwwFrameResult};
pub use speaker::{
    cosine_similarity, evaluate_sample_quality, extract_active_speech_from_frames,
    extract_voiced_speech_i16, has_pending_voice_enrollment, is_owner_profile_enrolled_on_disk, l2_normalize,
    load_wav_16k_f32, mark_owner_profile_dirty, owner_profile_status_summary,
    request_voice_enrollment, reset_saved_owner_profile, take_voice_enrollment_request,
    OwnerVoiceManager, OwnerVoiceProfile, SharedOwnerVoice, SpeakerEmbedder, VerifyOutcome,
    ENROLL_REQUIRED_SHOTS,
};
pub use stt::WhisperEngine;
pub use vad::{SchmittTriggerVad, SileroVad};
pub use wakeword::{detect_wake_word, WakeWordType};
pub use wakeword_engine::{UnifiedWakeWordEngine, WakeFrameStatus, WakeHit};
