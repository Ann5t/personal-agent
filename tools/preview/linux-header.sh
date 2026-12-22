# The signed header and the tar archive are added by sign.mjs.
set -eu
umask 077
case "$0" in /*) file=$0 ;; *) file=$PWD/$0 ;; esac
usage() {
    printf '用法  sh %s [--install | --server | --client | --executor | --uninstall | --extract 新目录]\n' "$0"
    printf '%s\n' '可在一台设备上组合使用桌面、主服务和计算端。--install 安装桌面与主服务程序，--client 只装桌面。' \
        '--server 安装或管理主服务。--executor 前台连接计算端。--uninstall 只移除桌面程序。'
}
action=${1-}
case "$action" in
    --help|-h) usage; exit 0 ;;
    ''|--install|--server|--client|--uninstall|--executor) [ "$#" -le 1 ] || exit 2 ;;
    --extract) [ "$#" -eq 2 ] || exit 2 ;;
    *) usage >&2; exit 2 ;;
esac
if [ -z "$action" ]; then
    if [ -t 0 ] && [ -t 1 ]; then
        printf '\n  Personal Agent · Linux x64\n\n'
        printf '%s\n' '  这次想做什么？同一台电脑可以同时开桌面、运行主服务、接收计算任务。' \
            '  一个工作区由一个主服务管理。以后可再次运行安装包，添加其他用途。' ''
        printf '%s\n' '  1  在这台电脑开始      安装桌面，可用本机主服务或连接已有主服务' \
            '  2  安装或管理主服务    让手机和其他电脑连接这里，无需桌面' \
            '  3  连接已有主服务      只装桌面，无需下载 Codex 或登录模型' \
            '  4  作为计算设备        在此终端接收任务，需计算设备专用邀请' \
            '  5  卸载本版桌面        保留配对、主服务和资料' \
            '  0  退出'
        while true; do
            printf '\n请选择 > '
            read -r answer || exit 0
            case "$answer" in
                1) action=--install ;;
                2) action=--server ;;
                3) action=--client ;;
                4) action=--executor ;;
                5) action=--uninstall ;;
                0|'') exit 0 ;;
                *) echo '请输入 0 到 5 之间的数字。'; continue ;;
            esac
            break
        done
    else
        action=--install
    fi
fi
if [ "$action" = --server ] && { [ ! -t 0 ] || [ ! -t 1 ]; }; then
    echo '请在交互终端运行，使用 SSH 时可以加 -t。' >&2
    exit 2
fi
stage=$(mktemp -d "${TMPDIR:-/tmp}/pa-install.XXXXXXXX")
cleanup() {
    # All staged members are regular files in these two private directories.
    rm -f -- "$stage/payload" "$stage/linux/host/"* "$stage/linux/"*.txt \
        "$stage/linux/LICENSE" "$stage/linux/COPYING" "$stage/linux/preview-version" \
        "$stage/linux/app.svg" "$stage/linux/install-chat.sh" "$stage/linux/personal-agent-slint"
    rmdir -- "$stage/linux/host" "$stage/linux" "$stage" 2>/dev/null || true
}
trap cleanup EXIT
printf '%s\n' '正在校验安装文件…'
tail -c __SIZE__ "$file" > "$stage/payload"
printf '%s  %s\n' __HASH__ "$stage/payload" | sha256sum -c --status - || {
    printf '安装文件不完整，请重新下载。\n' >&2
    exit 1
}
out=$stage
if [ "$action" = --extract ]; then
    mkdir -- "$2"
    out=$2
fi
tar -xzf "$stage/payload" -C "$out"
host="$out/linux/host"
# The desktop already embeds this exact large CJK font. Store it only once.
if [ "$action" != --client ] && [ "$action" != --uninstall ]; then
    read -r offset length digest < "$host/font.range"
    dd if="$out/linux/personal-agent-slint" of="$host/NotoSansSC.ttf" bs=1M \
        iflag=skip_bytes,count_bytes skip="$offset" count="$length" status=none
    [ "$(sha256sum < "$host/NotoSansSC.ttf" | cut -d' ' -f1)" = "$digest" ] || {
        printf '中文字体校验失败，请重新下载安装文件。\n' >&2
        exit 1
    }
fi
rm -f -- "$host/font.range"
case "$action" in
    --extract) ;;
    --server) PA_SETUP_ARCHIVES=$(dirname -- "$file") sh "$host/pa-server.sh" ;;
    --executor)
        version=$(cat "$host/preview-version")
        base=${PA_SERVER_HOME:-"$HOME/.local/share/personal-agent/$version"}
        "$host/agent-chat-service" --executor "${base%/}-executor" ;;
    *) sh "$out/linux/install-chat.sh" "$action" ;;
esac
exit 0
