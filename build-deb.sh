#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$REPO_DIR"

PKG_NAME="voice-ai"
PKG_VERSION="$(awk -F'"' '/^version =/{print $2; exit}' Cargo.toml)"
ARCH="amd64"
BUILDER_IMAGE="voice-ai-deb-builder:noble"
TARGET_VOL="voice-ai-noble-target"
DIST_DIR="${REPO_DIR}/dist"
OUT_DEB="${DIST_DIR}/${PKG_NAME}_${PKG_VERSION}_${ARCH}.deb"

if ! command -v docker >/dev/null 2>&1; then
    echo "❌ Cần 'docker' để biên dịch binary tương thích Ubuntu 24.04+ / Debian 13+." >&2
    exit 1
fi
if ! command -v dpkg-deb >/dev/null 2>&1; then
    echo "❌ Thiếu 'dpkg-deb' (cài gói dpkg)." >&2
    exit 1
fi

echo "🐳 [1/4] Chuẩn bị Docker builder Ubuntu 24.04 (glibc 2.39, GCC 13)..."
docker build -f packaging/Dockerfile -t "$BUILDER_IMAGE" packaging

BIN_OUT_DIR="$(mktemp -d /tmp/voice-ai-deb-bin-XXXXXX)"
STAGE_DIR="$(mktemp -d /tmp/voice-ai-deb-stage-XXXXXX)"
cleanup() {
    rm -rf "$BIN_OUT_DIR" "$STAGE_DIR"
}
trap cleanup EXIT

CARGO_MOUNTS=()
[[ -d "${HOME}/.cargo/registry" ]] && CARGO_MOUNTS+=(-v "${HOME}/.cargo/registry:/usr/local/cargo/registry:ro")
[[ -d "${HOME}/.cargo/git" ]] && CARGO_MOUNTS+=(-v "${HOME}/.cargo/git:/usr/local/cargo/git:ro")
[[ -d "${HOME}/.cache/ort.pyke.io" ]] && CARGO_MOUNTS+=(-v "${HOME}/.cache/ort.pyke.io:/ort-cache:ro")

CARGO_OFFLINE_FLAG=""
if [[ -d "${HOME}/.cargo/registry/cache" ]] && find "${HOME}/.cargo/registry/cache" -name '*.crate' | grep -q .; then
    CARGO_OFFLINE_FLAG="--offline"
fi

echo "🦀 [2/4] Biên dịch bản release trong Ubuntu 24.04 (tương thích Ubuntu 24.04–26.04 & Debian 13+)..."
docker run --rm \
    -v "${REPO_DIR}:/src:ro" \
    -v "${TARGET_VOL}:/build-target" \
    -v "${BIN_OUT_DIR}:/out" \
    "${CARGO_MOUNTS[@]}" \
    -e CARGO_TARGET_DIR=/build-target \
    "$BUILDER_IMAGE" \
    bash -ceu "
        set -euo pipefail
        mkdir -p /src-work /root/.cache
        if [ -d /ort-cache ]; then
            cp -a /ort-cache /root/.cache/ort.pyke.io
        fi
        cp -a /src/Cargo.toml /src/Cargo.lock /src/src /src/benches /src-work/ 2>/dev/null || cp -a /src/Cargo.toml /src/Cargo.lock /src/src /src-work/
        cd /src-work
        if ! cargo build ${CARGO_OFFLINE_FLAG} --release --bin ai-assistant; then
            echo '⚠️ Thử lại cargo build (online fallback)...'
            cargo build --release --bin ai-assistant
        fi
        cp /build-target/release/ai-assistant /out/ai-assistant
        strip --strip-unneeded /out/ai-assistant || true

        if cargo build ${CARGO_OFFLINE_FLAG} --release --bin voice-overlay --features gtk-overlay 2>/dev/null \
           || cargo build --release --bin voice-overlay --features gtk-overlay 2>/dev/null; then
            cp /build-target/release/voice-overlay /out/voice-overlay
            strip --strip-unneeded /out/voice-overlay || true
        else
            echo 'ℹ️ Bỏ qua GTK4 fallback voice-overlay trên Noble (sử dụng Quickshell/CLI).'
        fi
    "

if [[ ! -x "${BIN_OUT_DIR}/ai-assistant" ]]; then
    echo "❌ Biên dịch ai-assistant trong Docker thất bại." >&2
    exit 1
fi

MAX_BAD_GLIBC="$(objdump -T "${BIN_OUT_DIR}/ai-assistant" | grep -oE 'GLIBC_2\.(4[0-9]|[5-9][0-9])' | sort -Vu || true)"
if [[ -n "$MAX_BAD_GLIBC" ]]; then
    echo "❌ Phát hiện symbol GLIBC > 2.39 trong binary:" >&2
    echo "$MAX_BAD_GLIBC" >&2
    exit 1
fi
echo "✅ Xác minh ABI thành công: max GLIBC <= 2.39 (chạy được từ Ubuntu 24.04+ và Debian 13+)."

echo "📦 [3/4] Đóng gói cây thư mục Debian (.deb)..."
mkdir -p \
    "${STAGE_DIR}/DEBIAN" \
    "${STAGE_DIR}/usr/bin" \
    "${STAGE_DIR}/usr/lib/systemd/user" \
    "${STAGE_DIR}/usr/share/voice-ai/overlay" \
    "${STAGE_DIR}/usr/share/voice-ai/models/vad" \
    "${STAGE_DIR}/usr/share/voice-ai/models/wakeword" \
    "${STAGE_DIR}/usr/share/voice-ai/models/speaker" \
    "${STAGE_DIR}/usr/share/gnome-shell/extensions/voice-ai-toggle@ngoctu" \
    "${STAGE_DIR}/usr/share/applications" \
    "${STAGE_DIR}/usr/share/doc/${PKG_NAME}"

install -m 0755 "${BIN_OUT_DIR}/ai-assistant" "${STAGE_DIR}/usr/bin/ai-assistant-rs"
EXTRA_GTK_DEPS=""
if [[ -x "${BIN_OUT_DIR}/voice-overlay" ]]; then
    install -m 0755 "${BIN_OUT_DIR}/voice-overlay" "${STAGE_DIR}/usr/bin/voice-overlay"
    EXTRA_GTK_DEPS=", libgtk-4-1, libglib2.0-0"
fi

install -m 0755 packaging/bin/ai-voice "${STAGE_DIR}/usr/bin/ai-voice"
install -m 0755 packaging/bin/voice-ai-setup "${STAGE_DIR}/usr/bin/voice-ai-setup"
install -m 0644 packaging/systemd/voice-ai.service "${STAGE_DIR}/usr/lib/systemd/user/voice-ai.service"
install -m 0644 overlay/VoiceOverlay.qml "${STAGE_DIR}/usr/share/voice-ai/overlay/VoiceOverlay.qml"
install -m 0644 models/vad/silero_vad.onnx "${STAGE_DIR}/usr/share/voice-ai/models/vad/silero_vad.onnx"
cp -a models/wakeword/. "${STAGE_DIR}/usr/share/voice-ai/models/wakeword/"
cp -a models/speaker/. "${STAGE_DIR}/usr/share/voice-ai/models/speaker/"
install -m 0644 gnome-extension/voice-ai-toggle@ngoctu/extension.js "${STAGE_DIR}/usr/share/gnome-shell/extensions/voice-ai-toggle@ngoctu/extension.js"
install -m 0644 gnome-extension/voice-ai-toggle@ngoctu/metadata.json "${STAGE_DIR}/usr/share/gnome-shell/extensions/voice-ai-toggle@ngoctu/metadata.json"
install -m 0644 gnome-extension/voice-ai-toggle@ngoctu/stylesheet.css "${STAGE_DIR}/usr/share/gnome-shell/extensions/voice-ai-toggle@ngoctu/stylesheet.css"
install -m 0644 packaging/applications/voice-ai.desktop "${STAGE_DIR}/usr/share/applications/voice-ai.desktop"
[[ -f README.md ]] && install -m 0644 README.md "${STAGE_DIR}/usr/share/doc/${PKG_NAME}/README.md"

INSTALLED_SIZE="$(du -sk "$STAGE_DIR" | awk '{print $1}')"

cat > "${STAGE_DIR}/DEBIAN/control" <<EOF
Package: ${PKG_NAME}
Version: ${PKG_VERSION}
Section: utils
Priority: optional
Architecture: ${ARCH}
Installed-Size: ${INSTALLED_SIZE}
Maintainer: TuNgocCoder <tudm.dev@gmail.com>
Depends: libc6 (>= 2.39), libstdc++6 (>= 13.1), libgcc-s1, libasound2t64 | libasound2, libssl3t64 | libssl3, libvulkan1, zlib1g, libzstd1, pipewire-bin, curl, ca-certificates${EXTRA_GTK_DEPS}
Recommends: wireplumber, xdg-utils, gnome-screenshot, libnotify-bin
Suggests: quickshell, ollama, vulkan-tools
Homepage: https://github.com/TuNgocCoder-zako/voiceAI_Rust
Description: Vietnamese Voice AI Assistant Daemon in Rust
 High-performance local Vietnamese voice assistant featuring Silero VAD,
 openWakeWord, Whisper STT (Vulkan GPU with automatic CPU fallback),
 Speaker Verification (CAM++), fast-path NLU, Piper TTS, and Glassmorphism UI.
 Supports Ubuntu 24.04+ and Debian 13+.
EOF

cat > "${STAGE_DIR}/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = "configure" ]; then
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database -q /usr/share/applications || true
    fi
    echo ""
    echo "============================================================"
    echo "  Voice AI Assistant v3.5.0 da duoc cai dat thanh cong!"
    echo "============================================================"
    echo "  Buoc tiep theo (chay bang tai khoan user thuong, KHONG sudo):"
    echo "    voice-ai-setup"
    echo ""
    echo "  Lenh nay se tu tai Whisper base + Piper TTS + Ollama (qwen3.8:2b),"
    echo "  bat dich vu nen voice-ai, gan phim tat Super+I va bat nut GNOME Quick Settings."
    echo "  (Neu dung GNOME Wayland, hay Dang xuat -> Dang nhap lai 1 lan de thay nut Quick Settings)."
    echo "============================================================"
    echo ""
fi
exit 0
EOF
chmod 0755 "${STAGE_DIR}/DEBIAN/postinst"

cat > "${STAGE_DIR}/DEBIAN/prerm" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = "remove" ] || [ "$1" = "purge" ]; then
    echo "ℹ️ Neu dang chay dich vu user, co the tat truoc bang: systemctl --user disable --now voice-ai"
fi
exit 0
EOF
chmod 0755 "${STAGE_DIR}/DEBIAN/prerm"

mkdir -p "$DIST_DIR"
echo "🛠️ [4/4] Tạo file ${OUT_DEB}..."
dpkg-deb --root-owner-group --build "$STAGE_DIR" "$OUT_DEB"

echo "✅ Đóng gói hoàn tất!"
ls -lh "$OUT_DEB"
dpkg-deb -I "$OUT_DEB"
