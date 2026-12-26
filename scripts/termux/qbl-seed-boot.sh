#!/data/data/com.termux/files/usr/bin/sh
# Автозапуск демона qbl-seed через Termux:Boot.
# Устанавливается в ~/.termux/boot/qbl-seed-boot.sh (chmod +x).

set -u

PATH="$HOME/bin:/data/data/com.termux/files/usr/bin${PATH:+:$PATH}"
export PATH

CONFIG="$HOME/.config/qbl-seed/seed.toml"
STATE_DIR="$HOME/.local/share/qbl-seed"
LOGFILE="$STATE_DIR/boot.log"
PIDFILE="$STATE_DIR/boot.pid"

mkdir -p "$STATE_DIR"

# Не запускать второй экземпляр, если цикл перезапуска или qbl-seed уже работают.
if [ -f "$PIDFILE" ]; then
    OLD_PID=$(cat "$PIDFILE" 2>/dev/null || true)
    case "$OLD_PID" in
        ''|*[!0-9]*) OLD_PID="" ;;
    esac
    if [ -n "$OLD_PID" ] && kill -0 "$OLD_PID" 2>/dev/null; then
        if [ ! -r "/proc/$OLD_PID/cmdline" ] || tr '\000' ' ' < "/proc/$OLD_PID/cmdline" 2>/dev/null | grep -q "qbl-seed"; then
            exit 0
        fi
    fi
    rm -f "$PIDFILE"
fi

if command -v pgrep >/dev/null 2>&1; then
    if pgrep -x qbl-seed >/dev/null 2>&1 || pgrep -f 'qbl-seed-supervisor' >/dev/null 2>&1; then
        exit 0
    fi
fi

if command -v termux-wake-lock >/dev/null 2>&1; then
    termux-wake-lock
fi

nohup sh -c '
    PIDFILE="$1"
    CONFIG="$2"
    LOGFILE="$3"
    cleanup() {
        rm -f "$PIDFILE"
        exit 0
    }
    trap cleanup INT TERM
    while true; do
        qbl-seed run --config "$CONFIG" >> "$LOGFILE" 2>&1
        RC=$?
        printf "%s qbl-seed exited (code=%s), restarting in 30s\n" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$RC" >> "$LOGFILE"
        sleep 30
    done
' qbl-seed-supervisor "$PIDFILE" "$CONFIG" "$LOGFILE" </dev/null >/dev/null 2>&1 &

echo "$!" > "$PIDFILE"
