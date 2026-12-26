#!/bin/sh
set -eu
umask 077
script=$(readlink -f -- "$0")
package=$(CDPATH='' cd -P -- "$(dirname -- "$script")" && pwd)
version=$(cat "$package/preview-version")
default="$HOME/.local/share/personal-agent/$version"
if [ -f "$package/instance" ] && [ "$script" = "$package/pa" ]; then
    default=$(dirname -- "$package")
fi
base=${PA_SERVER_HOME:-"$default"}
export PA_SERVER_HOME="$base"
case "${1:-}" in
    ''|menu|setup)
        # A cancelled first login has components and preferences but no
        # workspace yet. Resume that step rather than showing a stopped host.
        if [ -f "$base/host.json" ] && [ -f "$base/data/server.der" ]; then
            exec "$package/agent-chat-service" --setup menu
        fi
        exec "$package/agent-chat-service" --setup server ;;
esac
if [ "${1:-}" != install ] && [ "$(cat "$base/bin/preview-version" 2>/dev/null || :)" != "$version" ]; then
    echo "请先把预览版 $version 安装到空目录。" >&2
    exit 1
fi
export CODEX_HOME="${PA_CODEX_HOME:-$base/codex}"
db="$base/data"
app="$base/bin/agent-chat-service"
addr=${PA_LISTEN:-127.0.0.1:38126}
unit=${PA_UNIT:-personal-agent-chat}
case "$unit" in ""|*[!a-zA-Z0-9_-]*) exit 2;; esac
service="$HOME/.config/systemd/user/$unit.service"
own_unit() {
    [ -f "$service" ] && [ ! -L "$service" ] &&
        grep -Fxq '# Personal Agent managed unit' "$service" &&
        grep -Fxq "ExecStart=\"$base/bin/pa\" start" "$service"
}
# Manual installs have no host.json. Match setup/runtime.rs::parse_codex for
# the full CLI. The service still checks tool isolation at startup.
check_cli() {
    cli=$(command -v codex || :)
    python3 -IB - "$cli" "$1" <<'PY'
import os
import re
import subprocess
import sys
import tempfile

cli, action = sys.argv[1:]
hint = ("请运行 pa menu，按向导准备独立组件，无需更换系统 CLI。\n"
        "若继续手动管理，请把 Codex CLI 0.179.0 或更高正式版的目录放在 PATH 首位，"
        "再在同一终端运行 pa login 和 pa start。")
if not cli:
    sys.exit("找不到 Codex CLI。" + hint)

try:
    with tempfile.TemporaryDirectory() as work:
        tmp = os.path.join(work, "tmp")
        os.mkdir(tmp)
        result = subprocess.run(
            [os.path.abspath(cli), "--version"], cwd=work, timeout=5, check=True,
            env=dict(PATH=os.environ["PATH"], HOME=work, CODEX_HOME=work, TMPDIR=tmp),
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    banner = result.stdout.decode() if len(result.stdout) <= 4096 else ""
except (OSError, subprocess.SubprocessError, UnicodeError):
    banner = ""

number = r"(0|[1-9][0-9]{0,19})"
stable = re.fullmatch(r"codex-cli \s*" + r"\.".join([number] * 3) +
                      r"(?:\+[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*)?\s*", banner)
reason = "无法确认 Codex CLI 的正式版本。"
if stable:
    version = tuple(map(int, stable.groups()))
    if max(version) < 2**64 and version >= (0, 179, 0):
        sys.exit(0)
    reason = "当前 Codex CLI " + ".".join(stable.groups()) + " 不满足本版工具隔离的版本要求。"

if action == "login":
    sys.exit(reason + "即使登录成功，主服务也可能无法回复。尚未开始登录。\n" + hint)
# Foreground startup stays available even without a usable model.
if banner.startswith("codex-cli "):
    print(reason + "仍可启动主服务查看已有内容，模型可能无法回复。\n" + hint, file=sys.stderr)
PY
}
python=python3
managed=0
if [ -f "$base/host.json" ]; then
    managed=1
    case "${1:-}" in
        login) exec "$app" --setup login ;;
        start) exec "$app" --setup managed ;;
        history|compare-method|trace|backup|verify|restore|review-restore|accept-restore|doctor)
            python=$("$app" --setup runtime-python) ;;
        pair|invite|invite-file|invite-executor)
            if [ -z "${PA_LISTEN:-}" ]; then addr=$("$app" --setup address); fi ;;
    esac
else
    case "${1:-}" in
        login|start|enable) python3 -B "$base/bin/pa_maintenance.py" model-home "$base" "$CODEX_HOME" ;;
    esac
fi
if [ -f "$base/bin/bench_job.py" ]; then
    export PA_BENCH_WORKER="$base/bin/bench_job.py"
fi
case "${1:-}" in
 proxy|network) exec "$app" --setup network ;;
 tools-check) exec /usr/bin/python3 -IB "$base/bin/bench_job.py" --check ;;

 window-check) exec /usr/bin/python3 -IB "$base/bin/window_job.py" --check ;;
 history)
    shift
    exec "$python" -B "$base/bin/assistant_archive.py" "$@" ;;
 compare-method)
    if [ "$managed" = 1 ]; then
        PA_MODEL_CLI=$("$app" --setup runtime-model)
        export PA_MODEL_CLI
    fi
    shift
    exec "$python" -B "$base/bin/method_compare.py" "$@" ;;
 trace)
    shift
    exec "$python" -B "$base/bin/task_trace.py" "$base" "$@" ;;
 backup|verify|restore|review-restore|accept-restore|doctor)
    mode=$1
    shift
    exec "$python" -B "$base/bin/pa_maintenance.py" "$mode" "$base" "$@" ;;
 install)
    binary=${2:-"$package/agent-chat-service"}
    [ "$("$binary" --version)" = "$version" ] || { echo "安装包版本不一致" >&2; exit 1; }
    mode=package
    if [ -n "${2:-}" ]; then mode=source; fi
    python3 -B "$package/pa_maintenance.py" install "$base" "$binary" "$mode"
    echo "Installed: $base/bin/pa"
    ;;
 enable)
    test -x "$app" || { echo "Run install first" >&2; exit 1; }
    if [ "$managed" = 1 ]; then
        # Managed startup restores both absolute binary paths from host.json.
        cli=/usr/bin/env
    else
        cli=$(command -v codex) || { echo "请先运行主服务管理菜单。" >&2; exit 1; }
    fi
    systemctl --user show-environment >/dev/null
    mkdir -p "$(dirname "$service")"
    if { [ -e "$service" ] || [ -L "$service" ]; } && ! own_unit; then
        echo "服务名 $unit 已被其他安装占用，未替换。请先从原来的管理菜单停用它。" >&2; exit 1
    fi
    # Store paths only. Do not copy the login shell environment into the unit.
    for value in "$base" "$CODEX_HOME" "$cli" "$addr"; do
        case "$value" in *'"'*|*'\\'*|*'%'*|*'$'*|*'
'*) echo "Unsupported unit path or address" >&2; exit 1;; esac
    done
    # The setup process snapshots the previous unit before replacing it.
    "$app" --setup unit-enable "$unit" <<EOF
# Personal Agent managed unit
[Unit]
Description=Personal Agent chat
[Service]
ExecStart="$base/bin/pa" start
Environment="PA_LOGIN_START=1" "PA_SERVER_HOME=$base" "PA_CODEX_HOME=$CODEX_HOME" "PA_LISTEN=$addr"
Environment="PATH=$(dirname "$cli"):/usr/local/bin:/usr/bin:/bin"
EnvironmentFile=-$base/service.env
Restart=on-failure
RestartSec=3
UMask=0077
[Install]
WantedBy=default.target
EOF
    ;;
 disable)
    own_unit || { echo "没有找到属于这次安装的后台服务。" >&2; exit 1; }
    "$app" --setup unit-disable "$unit" ;;
 status)
    result=0
    "$app" --status "$db" || result=$?
    if own_unit &&
        command -v systemctl >/dev/null 2>&1 &&
        systemctl --user show-environment >/dev/null 2>&1; then
        state=$(systemctl --user is-active "$unit.service" 2>/dev/null) || :
        printf '用户服务 %s  %s\n' "$unit" "${state:-unknown}"
    fi
    exit "$result" ;;
 version|--version) exec "$app" --version ;;
 login)
    check_cli login
    exec "$cli" login ;;
 executor)
    # This explicit foreground role does not start the service or need a login.
    if [ -n "${2:-}" ]; then exec "$app" --executor "${base%/}-executor" "$2"; fi
    exec "$app" --executor "${base%/}-executor" ;;
 invite-executor) exec "$app" --invite-executor "$db" "${2:-$addr}" ;;
 start)
    if [ -z "${PA_MODEL_CLI:-}" ]; then check_cli start; fi
    if [ -f "$base/bin/window_job.py" ]; then
        export PA_WINDOW_WORKER="$base/bin/window_job.py"
    fi
    if [ -f "$base/bin/media_job.py" ]; then
        export PA_MEDIA_WORKER="${PA_MEDIA_WORKER:-$base/bin/media_job.py}"
        interpreter="$base/media/bin/python"
        if [ ! -x "$interpreter" ]; then interpreter=python3; fi
        export PA_MEDIA_PYTHON="${PA_MEDIA_PYTHON:-$interpreter}"
    fi
    if [ -n "${MINERU_TOKEN:-}" ] && [ -f "$base/bin/mineru_job.py" ]; then
        export PA_MINERU_WORKER="${PA_MINERU_WORKER:-$base/bin/mineru_job.py}"
        interpreter="$base/mineru/bin/python"
        if [ ! -x "$interpreter" ]; then interpreter=python3; fi
        export PA_MINERU_PYTHON="${PA_MINERU_PYTHON:-$interpreter}"
    fi
    if [ -f "$base/bin/discovery_job.py" ]; then
        export PA_DISCOVERY_WORKER="${PA_DISCOVERY_WORKER:-$base/bin/discovery_job.py}"
        export PA_DISCOVERY_PYTHON="${PA_DISCOVERY_PYTHON:-python3}"
    fi
    exec "$app" --listen "$db" "$addr" ;;
 pair) shift; exec "$app" --pair "$db" "$@" ;;
 invite-file)
    file=$(mktemp "$base/invite-XXXXXXXX.pa1")
    if "$app" --invite "$db" "${2:-$addr}" > "$file"; then
        case "${2:-$addr}" in
            127.*|localhost:*|'[::1]:'*|0.0.0.0:*|'[::]:'*)
                echo '这份邀请通常只能在本机使用。连接手机请确认监听地址，再运行 pa pair。' >&2 ;;
        esac
        printf '%s\n' "$file"
    else
        rm -- "$file"; exit 1
    fi ;;
 invite) exec "$app" --invite "$db" "${2:-$addr}" ;;
 devices) exec "$app" --devices "$db" ;;
 revoke|restore-device) exec "$app" "--$1" "$db" "${2:?device id required}" ;;
 *) echo "pa [menu] | proxy | install [binary] | backup DIR | verify DIR | restore DIR NEW_HOME | review-restore NEW_HOME | accept-restore NEW_HOME CODE | compare-method ... | doctor | version | window-check | tools-check | history pack ... | history check FILE | trace [ID [LOG ...]] | login | start | enable | disable | status | pair [--code] [host:port] | invite [host:port] | invite-file [host:port] | executor [name] | invite-executor [host:port] | devices | revoke ID | restore-device ID" >&2; exit 2 ;;
esac
