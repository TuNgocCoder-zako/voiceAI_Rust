use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UserMemory {
    pub notes: Vec<String>,
    pub facts: Vec<String>,
}

static GLOBAL_MEMORY: LazyLock<MemoryManager> = LazyLock::new(MemoryManager::new);

pub struct MemoryManager {
    file_path: PathBuf,
    memory: Mutex<UserMemory>,
}

impl MemoryManager {
    pub fn global() -> &'static Self {
        &GLOBAL_MEMORY
    }

    pub fn new() -> Self {
        let dir = dirs::data_local_dir()
            .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".local/share"))
            .join("voice-ai");
        let _ = fs::create_dir_all(&dir);
        Self::load_from_path(dir.join("memory.json"))
    }

    pub fn load_from_path(file_path: PathBuf) -> Self {
        let memory = if file_path.exists() {
            fs::read_to_string(&file_path)
                .ok()
                .and_then(|data| serde_json::from_str(&data).ok())
                .unwrap_or_default()
        } else {
            UserMemory::default()
        };

        Self {
            file_path,
            memory: Mutex::new(memory),
        }
    }

    pub fn add_note(&self, note: &str) -> String {
        let clean = note.trim();
        if clean.is_empty() {
            return "Nội dung ghi chú đang trống.".to_string();
        }
        let mut mem = self.memory.lock().unwrap();
        if !mem
            .notes
            .iter()
            .any(|n| n.trim().eq_ignore_ascii_case(clean))
        {
            mem.notes.push(clean.to_string());
            self.save(&mem);
        }
        format!("Đã lưu ghi chú '{}' cho bạn rồi nhé.", clean)
    }

    pub fn read_notes(&self) -> String {
        let mem = self.memory.lock().unwrap();
        if mem.notes.is_empty() {
            "Hiện tại bạn chưa có ghi chú nào được lưu.".to_string()
        } else {
            let list = mem
                .notes
                .iter()
                .enumerate()
                .map(|(i, n)| format!("{}. {}", i + 1, n))
                .collect::<Vec<_>>()
                .join("\n");
            format!("Danh sách các ghi chú của bạn:\n{}", list)
        }
    }

    pub fn remove_note(&self, target: &str) -> String {
        let q = target.trim();
        let mut mem = self.memory.lock().unwrap();
        if mem.notes.is_empty() {
            return "Hiện chưa có ghi chú nào để xóa.".to_string();
        }

        let digits: String = q.chars().filter(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() && q.split_whitespace().count() <= 3 {
            if let Ok(idx) = digits.parse::<usize>() {
                if idx >= 1 && idx <= mem.notes.len() {
                    let removed = mem.notes.remove(idx - 1);
                    self.save(&mem);
                    return format!("Đã xóa ghi chú số {}: '{}'.", idx, removed);
                }
            }
        }

        let q_low = q.to_lowercase();
        let before = mem.notes.len();
        mem.notes.retain(|n| !n.to_lowercase().contains(&q_low));
        let removed_cnt = before - mem.notes.len();
        if removed_cnt > 0 {
            self.save(&mem);
            format!("Đã xóa {} ghi chú khớp với '{}'.", removed_cnt, q)
        } else {
            format!("Không tìm thấy ghi chú nào khớp với '{}'.", q)
        }
    }

    pub fn clear_notes(&self) -> String {
        let mut mem = self.memory.lock().unwrap();
        let cnt = mem.notes.len();
        if cnt == 0 {
            return "Danh sách ghi chú vốn đang trống.".to_string();
        }
        mem.notes.clear();
        self.save(&mem);
        format!("Đã xóa toàn bộ {} ghi chú của bạn.", cnt)
    }

    pub fn add_fact(&self, fact: &str) -> String {
        let clean = fact.trim();
        if clean.is_empty() {
            return "Nội dung thông tin cần nhớ đang trống.".to_string();
        }
        let mut mem = self.memory.lock().unwrap();
        if !mem
            .facts
            .iter()
            .any(|f| f.trim().eq_ignore_ascii_case(clean))
        {
            mem.facts.push(clean.to_string());
            self.save(&mem);
        }
        format!("Tôi đã ghi nhớ thông tin '{}' vào bộ nhớ dài hạn.", clean)
    }

    pub fn list_facts(&self) -> String {
        let mem = self.memory.lock().unwrap();
        if mem.facts.is_empty() {
            "Tôi chưa lưu thông tin cá nhân dài hạn nào về bạn.".to_string()
        } else {
            let list = mem
                .facts
                .iter()
                .enumerate()
                .map(|(i, f)| format!("{}. {}", i + 1, f))
                .collect::<Vec<_>>()
                .join("\n");
            format!("Những thông tin dài hạn tôi đang nhớ về bạn:\n{}", list)
        }
    }

    pub fn forget_fact(&self, target: &str) -> String {
        let q = target.trim();
        let q_low = q.to_lowercase();
        let mut mem = self.memory.lock().unwrap();
        if mem.facts.is_empty() {
            return "Hiện chưa có thông tin dài hạn nào để xóa.".to_string();
        }
        let before = mem.facts.len();
        mem.facts.retain(|f| !f.to_lowercase().contains(&q_low));
        if mem.facts.len() < before {
            self.save(&mem);
            format!("Đã quên thông tin liên quan đến '{}'.", q)
        } else {
            format!("Không tìm thấy thông tin nào khớp với '{}'.", q)
        }
    }

    /// Tạo ngữ cảnh ngắn gọn về thông tin & ghi chú gần nhất của chủ nhân để chèn vào System Prompt LLM.
    pub fn format_system_context(&self) -> String {
        let mem = self.memory.lock().unwrap();
        if mem.facts.is_empty() && mem.notes.is_empty() {
            return String::new();
        }
        let mut out = String::from("\n[Bộ nhớ cá nhân dài hạn của chủ nhân]:");
        if !mem.facts.is_empty() {
            out.push_str("\n- Thông tin đã nhớ:");
            for fact in mem.facts.iter().rev().take(8).rev() {
                out.push_str(&format!("\n  * {}", fact));
            }
        }
        if !mem.notes.is_empty() {
            out.push_str("\n- Ghi chú gần đây:");
            for note in mem.notes.iter().rev().take(6).rev() {
                out.push_str(&format!("\n  * {}", note));
            }
        }
        out
    }

    fn save(&self, mem: &UserMemory) {
        if let Some(parent) = self.file_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(data) = serde_json::to_string_pretty(mem) {
            let tmp = self.file_path.with_extension("json.tmp");
            if fs::write(&tmp, &data).is_ok() {
                let _ = fs::rename(&tmp, &self.file_path);
            } else {
                let _ = fs::write(&self.file_path, data);
            }
        }
    }
}

impl Default for MemoryManager {
    fn default() -> Self {
        Self::new()
    }
}

use crate::ai::ChatMessage;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Bộ nhớ ngữ cảnh hội thoại ngắn hạn (trượt N tin nhắn gần nhất, tự hết hạn theo TTL)
pub struct ConversationHistory {
    messages: VecDeque<ChatMessage>,
    max_messages: usize,
    ttl: Duration,
    last_updated: Option<Instant>,
}

impl ConversationHistory {
    pub fn new(max_turns: usize, ttl_secs: u64) -> Self {
        Self {
            messages: VecDeque::with_capacity(max_turns * 2),
            max_messages: max_turns * 2,
            ttl: Duration::from_secs(ttl_secs),
            last_updated: None,
        }
    }

    pub fn clear(&mut self) {
        self.messages.clear();
        self.last_updated = None;
    }

    fn expire_if_stale(&mut self) {
        if let Some(last) = self.last_updated {
            if last.elapsed() > self.ttl {
                self.messages.clear();
                self.last_updated = None;
            }
        }
    }

    pub fn build_messages(&mut self, system_prompt: &str, current_prompt: &str) -> Vec<ChatMessage> {
        self.expire_if_stale();
        let mut out = Vec::with_capacity(self.messages.len() + 2);
        out.push(ChatMessage::system(system_prompt));
        for m in &self.messages {
            out.push(m.clone());
        }
        out.push(ChatMessage::user(current_prompt));
        out
    }

    pub fn push_turn(&mut self, user_msg: &str, assistant_msg: &str) {
        self.expire_if_stale();
        self.messages.push_back(ChatMessage::user(user_msg));
        self.messages.push_back(ChatMessage::assistant(assistant_msg));
        while self.messages.len() > self.max_messages {
            self.messages.pop_front();
        }
        self.last_updated = Some(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_conversation_history_sliding_window() {
        let mut hist = ConversationHistory::new(2, 120);
        hist.push_turn("Câu 1", "Đáp 1");
        hist.push_turn("Câu 2", "Đáp 2");
        hist.push_turn("Câu 3", "Đáp 3");

        let msgs = hist.build_messages("SYS", "Câu 4");
        // 1 system + 4 history (Câu 2, Đáp 2, Câu 3, Đáp 3) + 1 current user = 6
        assert_eq!(msgs.len(), 6);
        assert_eq!(msgs[1].content, "Câu 2");
        assert_eq!(msgs[5].content, "Câu 4");
    }

    #[test]
    fn test_persistent_memory_notes_facts_and_context() {
        let tmp = std::env::temp_dir().join("voice_ai_test_memory.json");
        let _ = fs::remove_file(&tmp);

        let mgr = MemoryManager::load_from_path(tmp.clone());
        assert!(mgr.format_system_context().is_empty());

        let r1 = mgr.add_note("Mua cà phê sáng");
        assert!(r1.contains("Mua cà phê sáng"));
        let _ = mgr.add_note("Họp team lúc 9 giờ");
        let _ = mgr.add_fact("Tên chủ nhân là Tú");

        let ctx = mgr.format_system_context();
        assert!(ctx.contains("Tên chủ nhân là Tú"));
        assert!(ctx.contains("Họp team lúc 9 giờ"));

        let del = mgr.remove_note("số 1");
        assert!(del.contains("Mua cà phê sáng"));
        assert!(!mgr.read_notes().contains("Mua cà phê sáng"));
        assert!(mgr.read_notes().contains("Họp team lúc 9 giờ"));

        assert!(mgr.forget_fact("Tú").contains("Đã quên"));
        assert!(mgr.list_facts().contains("chưa lưu"));

        // Tải lại từ đĩa phải giữ ghi chú còn lại
        let reloaded = MemoryManager::load_from_path(tmp.clone());
        assert!(reloaded.read_notes().contains("Họp team lúc 9 giờ"));

        let _ = fs::remove_file(&tmp);
    }
}
