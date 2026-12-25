#!/bin/sh
# Живая проверка плеера на Linux: события хуков -> окна mpv.
# На Linux без экрана: xvfb-run -a sh scripts/smoke.sh
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
export BRAINROT_HOME="${TMPDIR:-/tmp}/brainrot-smoke-$$"
mkdir -p "$BRAINROT_HOME"
echo '{}' >"$BRAINROT_HOME/log.jsonl"
# В плагине роликов нет, рисуем свои.
mkdir "$BRAINROT_HOME/clips"
for color in red green blue yellow orange; do
    ffmpeg -v error -f lavfi -i "color=$color:s=360x640:r=30:d=20" -pix_fmt yuv420p "$BRAINROT_HOME/clips/$color.mp4"
done
trap '"$root/plugin/bin/brainrot" off' EXIT

# mpv запускается через обёртку с журналом: если он упадёт, будет видно почему.
real=$(command -v mpv)
mkdir "$BRAINROT_HOME/path"
cat >"$BRAINROT_HOME/path/mpv" <<END
#!/bin/sh
exec "$real" --log-file="$BRAINROT_HOME/mpv-\$\$.log" "\$@"
END
chmod +x "$BRAINROT_HOME/path/mpv"
export PATH="$BRAINROT_HOME/path:$PATH"

# Без аргументов, как у Codex.
event() {
    printf '{"session_id":"%s","transcript_path":"%s","hook_event_name":"%s"}' \
        "$1" "$BRAINROT_HOME/log.jsonl" "$2" | "$root/plugin/bin/brainrot"
}
expect() {
    for _ in 1 2 3 4 5 6 7 8 9 10; do
        count=$(pgrep -f -- '--title=Brainrot' | wc -l | tr -d ' ')
        [ "$count" -eq "$1" ] && echo "ok: $2" && return
        sleep 1
    done
    echo "FAIL: $2: окон $count, ожидалось $1" >&2
    echo "плеер: $(pgrep -fl 'brainrot.* play' || echo 'не запущен')" >&2
    for log in "$BRAINROT_HOME"/mpv-*.log; do
        echo "--- $log" >&2
        tail -n 40 "$log" >&2
    done
    exit 1
}

event a UserPromptSubmit
expect 4 "задача началась"
sleep 5
expect 4 "mpv не падает"
event a PermissionRequest
expect 0 "агент ждёт ответа"
event a PostToolUse
expect 4 "агент продолжил"
echo '{"type":"text","text":"[Request interrupted by user]"}' >>"$BRAINROT_HOME/log.jsonl"
expect 0 "задачу прервали"
