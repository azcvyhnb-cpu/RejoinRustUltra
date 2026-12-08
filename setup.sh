#!/usr/bin/env bash
set -euo pipefail

# RejoinRustUltra (GARNT TOOL REJOIN — Rust ARM64) — 1-line Termux / UG Phone Installer
# ใช้งาน: curl -fsSL https://raw.githubusercontent.com/azcvyhnb-cpu/RejoinRustUltra/main/setup.sh | bash
REPO="${GARNT_REPO:-azcvyhnb-cpu/RejoinRustUltra}"
BIN_NAME="garnt-rejoin"
INSTALL_DIR="$HOME"
BIN_PATH="$INSTALL_DIR/$BIN_NAME"

echo "=== GARNT TOOL REJOIN (Rust) Installer ==="
if command -v termux-setup-storage >/dev/null 2>&1; then
    termux-setup-storage || true
fi

ARCH="$(uname -m)"
IS_ANDROID=0
if [ -d /system/bin ] || [ "$(uname -o 2>/dev/null || true)" = "Android" ]; then
    IS_ANDROID=1
fi
case "$ARCH" in
    aarch64|arm64) ASSET="garnt-rejoin-aarch64" ;;
    x86_64|amd64)
        if [ "$IS_ANDROID" = "1" ]; then
            ASSET="garnt-rejoin-x86_64"
        else
            ASSET="garnt-rejoin-x86_64-linux"
        fi
        ;;
    *)
        echo "ไม่รองรับสถาปัตยกรรม $ARCH สำหรับไบนารีสำเร็จรูป จะลองคอมไพล์จากซอร์สแทน"
        ASSET=""
        ;;
esac

if [ -n "$REPO" ] && [ -n "$ASSET" ]; then
    URL="https://github.com/${REPO}/releases/latest/download/${ASSET}"
    echo "กำลังดาวน์โหลดไบนารี ($ASSET) จาก $URL ..."
    if curl -fsSL "$URL" -o "${BIN_PATH}.tmp"; then
        chmod +x "${BIN_PATH}.tmp"
        mv "${BIN_PATH}.tmp" "$BIN_PATH"
        if [ -n "${PREFIX:-}" ] && [ -d "$PREFIX/bin" ] && [ -w "$PREFIX/bin" ]; then
            cp -f "$BIN_PATH" "$PREFIX/bin/$BIN_NAME"
            chmod +x "$PREFIX/bin/$BIN_NAME"
        fi
        echo "✅ ติดตั้งสำเร็จที่: $BIN_PATH"
        echo ""
        echo "วิธีรัน (โหมดรูท / UG Phone):"
        echo "  su -c \"export TERM=xterm-256color && $BIN_PATH\""
        echo "วิธีรัน (ไม่รูท):"
        echo "  $BIN_PATH"
        exit 0
    fi
    rm -f "${BIN_PATH}.tmp"
fi

# Local install (ถ้ามีไบนารีอยู่ในโฟลเดอร์ปัจจุบันแล้ว เช่น แตก zip)
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
for cand in "$SCRIPT_DIR/$ASSET" "$SCRIPT_DIR/$BIN_NAME"; do
    if [ -n "$ASSET" ] && [ -f "$cand" ]; then
        cp -f "$cand" "$BIN_PATH"
        chmod +x "$BIN_PATH"
        if [ -n "${PREFIX:-}" ] && [ -d "$PREFIX/bin" ] && [ -w "$PREFIX/bin" ]; then
            cp -f "$BIN_PATH" "$PREFIX/bin/$BIN_NAME"
            chmod +x "$PREFIX/bin/$BIN_NAME"
        fi
        echo "✅ ติดตั้งไบนารีจากโฟลเดอร์นี้สำเร็จ: $BIN_PATH"
        echo ""
        echo "วิธีรัน (โหมดรูท / UG Phone):"
        echo "  su -c \"export TERM=xterm-256color && $BIN_PATH\""
        echo "วิธีรัน (ไม่รูท):"
        echo "  $BIN_PATH"
        exit 0
    fi
done

echo "ไม่พบไบนารีสำเร็จรูป กำลังคอมไพล์จากซอร์ส Rust..."
if ! command -v cargo >/dev/null 2>&1; then
    echo "กรุณาติดตั้ง Rust ก่อน: pkg install rust clang"
    exit 1
fi
cd "$SCRIPT_DIR"
cargo build --release
cp -f "target/release/$BIN_NAME" "$BIN_PATH"
chmod +x "$BIN_PATH"
echo "✅ คอมไพล์และติดตั้งสำเร็จ: $BIN_PATH"
