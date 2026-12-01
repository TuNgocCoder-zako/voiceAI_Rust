#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
LOCAL_BIN="${HOME}/.local/bin"
BIN_TARGET="${REPO_DIR}/target/release/ai-assistant"
BIN_LINK="${LOCAL_BIN}/ai-assistant-rs"
VOICE_WRAPPER="${LOCAL_BIN}/ai-voice"
SYSTEMD_DIR="${HOME}/.config/systemd/user"
SERVICE_FILE="${SYSTEMD_DIR}/voice-ai.service"
PROFILE_PATH="${AI_ASSISTANT_OWNER_PROFILE:-${XDG_DATA_HOME:-${HOME}/.local/share}/voice-ai/owner_voice.json}"

FORCE_ENROLL=0
SKIP_ENROLL=0
ONLY_VERIFY=0

for arg in "$@"; do
    case "$arg" in
        enroll|--enroll|verify|--verify|auth)
            FORCE_ENROLL=1
            ;;
        --only-verify)
            ONLY_VERIFY=1
            FORCE_ENROLL=1
            ;;
        --no-enroll)
            SKIP_ENROLL=1
            ;;
        -h|--help)
            cat <<'EOF'
Cách dùng ./setup.sh:
  ./setup.sh              Cài đặt đầy đủ (tải model thiếu, build release, cài service) và xác minh giọng nói lần đầu
  ./setup.sh enroll       Đăng ký / ghi đè lại hồ sơ giọng nói chủ nhân (5 lần gọi 'Alexa')
  ./setup.sh --only-verify Chỉ mở bước xác minh giọng nói nếu đã build sẵn
  ./setup.sh --no-enroll  Chỉ cài đặt/build/cập nhật dịch vụ, bỏ qua bước thu âm ngay
EOF
            exit 0
            ;;
        *)
            echo "❌ Tham số không hợp lệ: $arg (dùng --help để xem hướng dẫn)" >&2
            exit 1
            ;;
    esac
done

cd "$REPO_DIR"

if [[ "$ONLY_VERIFY" -eq 1 && -x "$BIN_LINK" ]]; then
    echo "🎙️ Đang mở xác minh giọng nói chủ nhân (gọi 'Alexa' 5 lần)..."
    exec "$BIN_LINK" enroll
fi

echo "=== Voice AI Assistant — Cài đặt & Xác minh giọng nói chủ nhân ==="

if ! command -v cargo >/dev/null 2>&1; then
    echo "❌ Không tìm thấy 'cargo'. Vui lòng cài Rust (https://rustup.rs) trước." >&2
    exit 1
fi
if ! command -v curl >/dev/null 2>&1; then
    echo "❌ Không tìm thấy 'curl' để tải mô hình AI." >&2
    exit 1
fi

download_if_missing() {
    local url="$1"
    local dest="$2"
    if [[ -s "$dest" ]]; then
        return 0
    fi
    mkdir -p "$(dirname "$dest")"
    local tmp="${dest}.part"
    echo "⬇️  Đang tải $(basename "$dest")..."
    curl -fL --retry 3 --retry-delay 2 --progress-bar "$url" -o "$tmp"
    mv -f "$tmp" "$dest"
}

echo "1/5 Kiểm tra các mô hình AI cục bộ..."
download_if_missing \
    "https://github.com/snakers4/silero-vad/raw/master/src/silero_vad/data/silero_vad.onnx" \
    "models/vad/silero_vad.onnx"

BASE_OWW="https://github.com/dscripka/openWakeWord/releases/download/v0.5.1"
download_if_missing "${BASE_OWW}/melspectrogram.onnx"  "models/wakeword/melspectrogram.onnx"
download_if_missing "${BASE_OWW}/embedding_model.onnx" "models/wakeword/embedding_model.onnx"
download_if_missing "${BASE_OWW}/alexa_v0.1.onnx"      "models/wakeword/alexa_v0.1.onnx"
download_if_missing "${BASE_OWW}/hey_jarvis_v0.1.onnx" "models/wakeword/hey_jarvis_v0.1.onnx"

download_if_missing \
    "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx" \
    "models/speaker/campplus_sv_zh_en_16k.onnx"

mkdir -p models/whisper models/piper
if ! find models/whisper -maxdepth 2 -name '*.bin' -size +1M 2>/dev/null | grep -q .; then
    download_if_missing \
        "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin" \
        "models/whisper/ggml-base.bin"
fi

if ! find models/piper -maxdepth 1 -name '*.onnx' -size +1M 2>/dev/null | grep -q .; then
    download_if_missing \
        "https://huggingface.co/rhasspy/piper-voices/resolve/main/vi/vi_VN/vais1000/medium/vi_VN-vais1000-medium.onnx" \
        "models/piper/vi_VN-giong_nu_pho_thong-medium.onnx"
    download_if_missing \
        "https://huggingface.co/rhasspy/piper-voices/resolve/main/vi/vi_VN/vais1000/medium/vi_VN-vais1000-medium.onnx.json" \
        "models/piper/vi_VN-giong_nu_pho_thong-medium.onnx.json"
fi

echo "2/5 Biên dịch bản phát hành (release)..."
cargo build --release --bin ai-assistant

echo "3/5 Cài đặt lệnh ngắn (~/.local/bin/ai-assistant-rs và ~/.local/bin/ai-voice)..."
mkdir -p "$LOCAL_BIN"
ln -sf "$BIN_TARGET" "$BIN_LINK"

cat >"$VOICE_WRAPPER" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
BIN="${HOME}/.local/bin/ai-assistant-rs"
if [[ $# -eq 0 ]]; then
    exec "$BIN" enroll
fi
exec "$BIN" "$@"
EOF
chmod +x "$VOICE_WRAPPER"

WHISPER_MODEL=""
for candidate in \
    "${REPO_DIR}/models/whisper/ggml-large-v3-turbo-q5_0.bin" \
    "${REPO_DIR}/models/whisper/ggml-large-v3-turbo.bin" \
    "${REPO_DIR}/models/whisper/ggml-small.bin" \
    "${REPO_DIR}/models/whisper/ggml-base.bin"; do
    if [[ -s "$candidate" ]]; then
        WHISPER_MODEL="$candidate"
        break
    fi
done
if [[ -z "$WHISPER_MODEL" ]]; then
    WHISPER_MODEL="$(find "${REPO_DIR}/models/whisper" -maxdepth 2 -name '*.bin' | head -n 1 || true)"
fi

echo "4/5 Cập nhật & khởi động systemd user service (voice-ai.service)..."
if command -v systemctl >/dev/null 2>&1; then
    mkdir -p "$SYSTEMD_DIR"
    cat >"$SERVICE_FILE" <<EOF
[Unit]
Description=Voice AI Assistant Daemon (Rust Native)
Documentation=https://github.com/TuNgocCoder-zako/voiceAI_Rust
After=graphical-session.target pipewire.service pipewire-pulse.service
PartOf=graphical-session.target
Wants=pipewire.service

[Service]
Type=simple
WorkingDirectory=${REPO_DIR}
ExecStart=${BIN_LINK}
Restart=always
RestartSec=3
Environment=PATH=${LOCAL_BIN}:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
Environment=GGML_VK_VISIBLE_DEVICES=1
Environment=AI_ASSISTANT_WHISPER_GPU=0
Environment=AI_ASSISTANT_WHISPER_MODEL=${WHISPER_MODEL}
Environment=PICOVOICE_ACCESS_KEY=
Environment=AI_ASSISTANT_PORCUPINE_SENSITIVITY=0.65
PassEnvironment=WAYLAND_DISPLAY DISPLAY XDG_CURRENT_DESKTOP XDG_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS XAUTHORITY
StandardOutput=journal
StandardError=journal

[Install]
WantedBy=graphical-session.target
EOF
    systemctl --user daemon-reload
    systemctl --user enable voice-ai >/dev/null 2>&1 || true
    systemctl --user restart voice-ai || true
fi

echo "5/5 Xác minh giọng nói chủ nhân..."
if [[ "$SKIP_ENROLL" -eq 1 ]]; then
    echo "ℹ️ Đã bỏ qua thu âm ngay (--no-enroll). Khi dùng hãy chạy: ai-voice"
elif [[ "$FORCE_ENROLL" -eq 1 || ! -s "$PROFILE_PATH" ]]; then
    sleep 1
    echo "🎙️ Trợ lý đã mở chế độ xác minh giọng (5 lần gọi 'Alexa')."
    echo "   Nếu service nền chưa tự hiện Overlay, đang gửi lệnh kích hoạt..."
    "$BIN_LINK" enroll || true
else
    echo "✅ Đã có hồ sơ giọng chủ nhân tại: ${PROFILE_PATH}"
    "$BIN_LINK" voice-status || true
fi

if [[ ":${PATH}:" != *":${LOCAL_BIN}:"* ]]; then
    echo "💡 Gợi ý: Thêm 'export PATH=\"\$HOME/.local/bin:\$PATH\"' vào ~/.bashrc để dùng lệnh 'ai-voice' ở mọi thư mục."
fi

echo "🎉 Hoàn tất! Lệnh nhanh: 'ai-voice' (đăng ký giọng), 'ai-voice voice-status' (kiểm tra), 'ai-voice status' (trạng thái)."
