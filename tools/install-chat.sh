#!/bin/sh
# Current user's Slint desktop client. The web client and chat data live elsewhere.
set -eu
umask 077
fail() { printf '%s\n' "$*" >&2; exit 1; }
[ "$#" -le 1 ] || fail "用法：sh install-chat.sh [--rollback | --uninstall]"
mode=${1-}
case "$mode" in
    ''|--install) mode=--install ;;
    --rollback|--uninstall) ;;
    *) fail "未知操作 $mode" ;;
esac
src=$(CDPATH='' cd -P -- "$(dirname -- "$0")" && pwd)
id=io.github.ann5t.personalagent.chat
data=${XDG_DATA_HOME:-"$HOME/.local/share"}
case "$data" in /*) ;; *) fail "请为 XDG_DATA_HOME 使用绝对路径。" ;; esac
case "$data" in *'='*|*[[:cntrl:]]*) fail "桌面启动路径不能包含等号或控制字符。" ;; esac
base="$data/$id"
menu="$data/applications/$id.desktop"
app="$base/personal-agent-slint"
old="$base/previous"
if [ "$mode" = --install ]; then
    [ -s "$src/personal-agent-slint" ] && [ -s "$src/app.svg" ] || fail "请先完整解压客户端。"
    mkdir -p -- "$data/applications"
fi
if [ ! -e "$base" ] && [ ! -L "$base" ] && [ "$mode" = --install ]; then
    mkdir -- "$base"
    printf '%s\n' "$id" >"$base/.owned"
fi
[ -d "$base" ] && [ ! -L "$base" ] || fail "未找到由此脚本安装的客户端。"
exec 9<"$base"
flock -n 9 || fail "另一个安装程序正在运行。"
legal="$base/preview-licenses"
if [ -L "$legal" ] || { [ -e "$legal" ] && { [ ! -d "$legal" ] || [ ! -f "$legal/.owned" ]; }; }; then
    fail "许可目录已被占用。"
fi
for file in "$legal/.owned" "$legal/LICENSE" "$legal/COPYING" "$legal/THIRD-PARTY.txt" "$base/.owned" "$app" "$old" "$base/app.svg" "$base/install-chat.sh" "$menu"; do
    if [ -L "$file" ] || { [ -e "$file" ] && [ ! -f "$file" ]; }; then
        fail "目标文件类型异常，未作更改。"
    fi
done
grep -Fxq "$id" "$base/.owned" 2>/dev/null || fail "目录已有其他内容，未作更改。"
if [ -e "$menu" ] && ! grep -Fxq "X-PersonalAgent=$id" "$menu"; then
    fail "应用菜单入口已被占用，未作更改。"
fi
if [ "$mode" = --uninstall ]; then
    if [ -f "$legal/.owned" ]; then
        rm -f -- "$legal/COPYING" "$legal/LICENSE" "$legal/THIRD-PARTY.txt" "$legal/.owned"
        rmdir -- "$legal" 2>/dev/null || true
    fi
    rm -f -- "$menu" "$app" "$old" "$base/app.svg" "$base/install-chat.sh" "$base/.owned"
    rmdir -- "$base" 2>/dev/null || true
    echo "已卸载。配对信息、草稿与服务端数据已保留。"
    exit
fi

stage=$(mktemp -d "$base/.stage.XXXXXXXX")
entry=
cleanup() {
    if [ -n "$entry" ]; then rm -f -- "$entry"; fi
    rm -f -- "$stage/new" "$stage/old" "$stage/app.svg" "$stage/install-chat.sh"
    rmdir -- "$stage" || true
}
trap cleanup EXIT
if [ "$mode" = --rollback ]; then
    [ -s "$old" ] && [ -s "$app" ] || fail "没有可以回退的版本。"
    source="$old"
else
    source="$src/personal-agent-slint"
    install -m 644 "$src/app.svg" "$stage/app.svg"
    install -m 700 "$src/install-chat.sh" "$stage/install-chat.sh"
    if [ -f "$src/COPYING" ]; then
        mkdir -p -- "$legal"
        printf '%s\n' "$id" >"$legal/.owned"
        for name in LICENSE COPYING THIRD-PARTY.txt; do
            install -m 600 "$src/$name" "$legal/$name"
        done
    fi
    entry=$(mktemp "$data/applications/.$id.XXXXXXXX.desktop")
    # GIO checks argv[0] before expanding %% to %. Use a fixed executable
    # and pass our absolute path as a quoted argument, without a shell.
    exe=$(printf '%s' "$app" | sed 's/["$`\\]/\\&/g; s/\\/\\\\/g; s/%/%%/g')
    icon=$(printf '%s' "$base/app.svg" | sed 's/\\/\\\\/g')
    cat >"$entry" <<EOF
[Desktop Entry]
Type=Application
Name=Personal Agent Preview
Name[zh_CN]=Personal Agent 预览
Comment=Chat with your self-hosted assistant
Comment[zh_CN]=连接自己的助手，跨设备继续对话
Exec=/usr/bin/env -- "$exe" %f
Icon=$icon
Terminal=false
Categories=Network;Chat;
X-PersonalAgent=$id
EOF
    if command -v desktop-file-validate >/dev/null 2>&1; then
        desktop-file-validate "$entry"
    fi
fi
install -m 700 "$source" "$stage/new"
cmp -s "$source" "$stage/new" || fail "复制校验失败。"
if [ -s "$app" ] && ! cmp -s "$stage/new" "$app"; then
    install -m 700 "$app" "$stage/old"
    mv -fT -- "$stage/old" "$old"
fi
mv -fT -- "$stage/new" "$app"
if [ -n "$entry" ]; then
    mv -fT -- "$stage/app.svg" "$base/app.svg"
    mv -fT -- "$stage/install-chat.sh" "$base/install-chat.sh"
    mv -fT -- "$entry" "$menu"
    entry=
fi
if command -v fc-list >/dev/null 2>&1 && [ -z "$(fc-list :lang=zh family)" ]; then
    echo "未检测到中文字体。请先安装中文字体，如 Noto Sans CJK。" >&2
fi
printf '请从应用菜单打开 Personal Agent，或运行 %s\n' "$app"
