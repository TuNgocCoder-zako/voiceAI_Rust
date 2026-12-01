use std::process::{Child, Command, Stdio};

pub mod chime;
pub mod sanitize;
pub mod tts;

pub use chime::{play_chime, ChimeType};
pub use sanitize::{sanitize_text_for_voice, SentenceStreamSplitter};
pub use tts::{
    adjust_voice_speed, list_available_voices_summary, set_voice_by_query, set_voice_speed,
    PiperTts,
};

/// Khởi chạy luồng phát `pw-cat` gắn `media.role=Assistant` riêng biệt để không bị
/// lẫn hoặc kẹt trạng thái tắt tiếng từ các luồng `Music` của WirePlumber.
pub(crate) fn spawn_pw_cat_playback(sample_rate: u32) -> std::io::Result<Child> {
    let rate_str = sample_rate.to_string();
    Command::new("pw-cat")
        .args([
            "-p",
            "--media-role",
            "Assistant",
            "--properties",
            "application.name=ai-assistant-tts media.role=Assistant node.name=ai-assistant-tts",
            "--raw",
            "--rate",
            &rate_str,
            "--channels",
            "1",
            "--format",
            "s16",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}
