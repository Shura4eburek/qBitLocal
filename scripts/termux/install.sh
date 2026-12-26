#!/data/data/com.termux/files/usr/bin/sh
# Установка сида qbl-seed в Termux одной командой (docs/seed-termux.md).
# Перед запуском: на ПК `scripts/build-android-seed.sh --push` и
#   adb push scripts/termux/qbl-seed-boot.sh scripts/termux/install.sh /sdcard/Download/
#   adb push seed.toml /sdcard/Download/qbl-seed.toml        # если конфиг готовили на ПК
# В Termux: termux-setup-storage (разрешить доступ), затем
#   sh /sdcard/Download/install.sh
# Повторный запуск обновляет бинарь и boot-скрипт; seed.toml заменяется, только если
# в /sdcard/Download лежит новый qbl-seed.toml.

set -eu

SRC=/sdcard/Download
BIN="$HOME/bin"
CONF_DIR="$HOME/.config/qbl-seed"
STATE_DIR="$HOME/.local/share/qbl-seed"
BOOT_DIR="$HOME/.termux/boot"

if [ ! -r "$SRC/qbl-seed" ]; then
    echo "нет $SRC/qbl-seed: выполните termux-setup-storage и adb push бинаря" >&2
    exit 1
fi

if ! command -v termux-wake-lock >/dev/null 2>&1; then
    pkg install -y termux-api
fi

mkdir -p "$BIN" "$CONF_DIR" "$STATE_DIR" "$BOOT_DIR"

# Остановить работающий сид: цикл boot-скрипта перезапустит его с новым бинарём.
pkill -x qbl-seed 2>/dev/null || true

cp "$SRC/qbl-seed" "$BIN/qbl-seed.new"
chmod 700 "$BIN/qbl-seed.new"
mv -f "$BIN/qbl-seed.new" "$BIN/qbl-seed"

cp "$SRC/qbl-seed-boot.sh" "$BOOT_DIR/qbl-seed-boot.sh"
chmod 700 "$BOOT_DIR/qbl-seed-boot.sh"

if [ -r "$SRC/qbl-seed.toml" ]; then
    cp "$SRC/qbl-seed.toml" "$CONF_DIR/seed.toml"
    rm -f "$SRC/qbl-seed.toml"
fi
if [ ! -r "$CONF_DIR/seed.toml" ]; then
    echo "нет $CONF_DIR/seed.toml: положите конфиг (docs/seed-termux.md, раздел 3)" >&2
    exit 1
fi

"$BIN/qbl-seed" --version
"$BOOT_DIR/qbl-seed-boot.sh"
sleep 35
"$BIN/qbl-seed" status --config "$CONF_DIR/seed.toml" || true
echo "готово: сид запущен, после перезагрузки его поднимет Termux:Boot"
