#!/bin/sh
set -eu
umask 077
package=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
version=$(cat "$package/preview-version")
base=${PA_SERVER_HOME:-"$HOME/.local/share/personal-agent/$version"}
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
if [ -f "$base/bin/bench_job.py" ]; then
    export PA_BENCH_WORKER="$base/bin/bench_job.py"
fi
case "${1:-}" in
 tools-check) exec /usr/bin/python3 -IB "$base/bin/bench_job.py" --check ;;

 window-check) exec /usr/bin/python3 -IB "$base/bin/window_job.py" --check ;;
 history)
    shift
    exec python3 -B "$base/bin/assistant_archive.py" "$@" ;;
 compare-method)
    shift
    exec python3 -B "$base/bin/method_compare.py" "$@" ;;
 trace)
    shift
    exec python3 -B "$base/bin/task_trace.py" "$base" "$@" ;;
 backup|verify|restore|review-restore|accept-restore|doctor)
    mode=$1
    shift
    exec python3 -B "$base/bin/pa_maintenance.py" "$mode" "$base" "$@" ;;
 install)
    binary=${2:-"$package/agent-chat-service"}
    [ "$("$binary" --version)" = "$version" ] || { echo "安装包版本不一致" >&2; exit 1; }
    if [ -e "$base" ]; then
        # Accept an empty directory or a reviewed restore of this build only.
        python3 -B "$package/pa_maintenance.py" check-home "$base"
    fi
    mkdir -p "$base/bin" "$db"
    install -m 700 "$binary" "$base/bin/service.new"
    mv -f "$base/bin/service.new" "$app"
    for helper in preview-version pa_maintenance.py assistant_archive.py task_trace.py media_job.py mineru_job.py mineru_archive.py project_review.py memory_discovery.py discovery_job.py notification_review.py history_terms.py explore.py private_model.py method_exam.py method_compare.py notification-cases.json bench_job.py window_job.py window_host.py window_cdp.py window_web.py NotoSansSC.ttf OFL.txt; do
        if [ -f "$(dirname "$0")/$helper" ]; then
            install -m 600 "$(dirname "$0")/$helper" "$base/bin/$helper.new"
            mv -f "$base/bin/$helper.new" "$base/bin/$helper"
        fi
    done
    for notice in LICENSE COPYING THIRD-PARTY.txt requirements-mineru.txt requirements-media.txt; do
        if [ -f "$(dirname "$0")/$notice" ]; then
            install -m 600 "$(dirname "$0")/$notice" "$base/bin/$notice"
        fi
    done

    install -m 700 "$0" "$base/bin/pa.new"
    mv -f "$base/bin/pa.new" "$base/bin/pa"
    echo "Installed: $base/bin/pa"
    ;;
 enable)
    test -x "$app" || { echo "Run install first" >&2; exit 1; }
    cli=$(command -v codex) || { echo "Install Codex CLI first" >&2; exit 1; }
    systemctl --user show-environment >/dev/null
    mkdir -p "$(dirname "$service")"
    if [ -e "$service" ] && ! grep -Fxq '# Personal Agent managed unit' "$service"; then
        echo "Refusing to replace unmanaged unit" >&2; exit 1
    fi
    # Store paths only. Do not copy the login shell environment into the unit.
    for value in "$base" "$CODEX_HOME" "$cli" "$addr"; do
        case "$value" in *'"'*|*'\\'*|*'%'*|*'$'*|*'
'*) echo "Unsupported unit path or address" >&2; exit 1;; esac
    done
    tmp=$(mktemp "$service.XXXXXX")
    cat > "$tmp" <<EOF
# Personal Agent managed unit
[Unit]
Description=Personal Agent chat
[Service]
ExecStart="$base/bin/pa" start
Environment="PA_SERVER_HOME=$base" "PA_CODEX_HOME=$CODEX_HOME" "PA_LISTEN=$addr"
Environment="PATH=$(dirname "$cli"):/usr/local/bin:/usr/bin:/bin"
EnvironmentFile=-$base/service.env
Restart=on-failure
RestartSec=3
UMask=0077
[Install]
WantedBy=default.target
EOF
    mv "$tmp" "$service"
    systemctl --user daemon-reload
    systemctl --user enable "$unit.service"
    systemctl --user restart "$unit.service"
    ;;
 disable)
    grep -Fxq '# Personal Agent managed unit' "$service" || exit 1
    systemctl --user disable --now "$unit.service"
    rm -- "$service"
    systemctl --user daemon-reload ;;
 status) exec systemctl --user status "$unit.service" --no-pager ;;
 version|--version) exec "$app" --version ;;
 login) exec codex login ;;
 executor)
    # This explicit foreground role does not start the service or need a login.
    if [ -n "${2:-}" ]; then exec "$app" --executor "$base/executor" "$2"; fi
    exec "$app" --executor "$base/executor" ;;
 invite-executor) exec "$app" --invite-executor "$db" "${2:-$addr}" ;;
 start) command -v codex >/dev/null || { echo "Install Codex CLI first" >&2; exit 1; }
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
 *) echo "pa install [binary] | backup DIR | verify DIR | restore DIR NEW_HOME | review-restore NEW_HOME | accept-restore NEW_HOME CODE | compare-method ... | doctor | version | window-check | tools-check | history pack ... | history check FILE | trace [ID [LOG ...]] | login | start | enable | disable | status | pair [--code] [host:port] | invite [host:port] | invite-file [host:port] | executor [name] | invite-executor [host:port] | devices | revoke ID | restore-device ID" >&2; exit 2 ;;
esac
