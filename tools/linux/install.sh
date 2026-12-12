#!/bin/sh
# Install for this user only. The data directory is never part of the payload.
set -eu
umask 077
fail() { printf '%s\n' "$*" >&2; exit 1; }
cd "$(dirname "$0")"
id=io.github.ann5t.personalagent
data=${XDG_DATA_HOME:-"$HOME/.local/share"}
case "$data" in /*) ;; *) fail "数据目录需要使用绝对路径。" ;; esac
case "$data" in *'='*|*'"'*|*'`'*|*'$'*|*'\'*) fail "数据目录包含桌面菜单不支持的符号。" ;; esac
if printf '%s' "$data" | LC_ALL=C grep -q '[[:cntrl:]]'; then fail "数据目录包含控制字符。"; fi
base=$data/$id
menu=$data/applications/$id.desktop
bin=$HOME/.local/bin/personal-agent
installed=$base/personal-agent
if [ -L "$base" ] || [ -L "$menu" ]; then fail "安装位置已有链接，原文件已保留。"; fi
if [ -e "$base" ] && ! grep -Fxq "$id" "$base/.owned" 2>/dev/null; then
    fail "安装位置已有其他文件。原文件已保留。"
fi
if [ -e "$menu" ] && ! grep -Fxq "X-PersonalAgent=$id" "$menu" 2>/dev/null; then
    fail "菜单项已占用，原文件已保留。"
fi
lock=$data/PersonalAgent/active.lock
if [ -f "$lock" ]; then
    exec 9<"$lock"
    flock -n 9 || fail "请先用 personal-agent --stop 退出桌面服务。终端服务请按 Ctrl+C 停止。"
fi
case ${1-} in
    --uninstall)
        if [ ! -f "$base/.owned" ]; then fail "没有找到已安装的个人助手。"; fi
        if [ "$(readlink "$bin" || true)" = "$installed" ]; then rm -f -- "$bin"; fi
        rm -f -- "$menu" "$installed" "$base/mark.svg" "$base/THIRD-PARTY.txt" "$base/.owned"
        rmdir -- "$base" 2>/dev/null || true
        printf '%s\n' '已卸载。对话、资料和设置仍保留在本机。'
        exit 0 ;;
    '') ;;
    *) fail "用 ./install.sh 安装或升级。用 ./install.sh --uninstall 卸载。" ;;
esac
sha256sum --status -c CONTENTS.sha256 || fail "文件不完整或已变化，请重新下载。"
cpu=$(uname -m)
elf=$(od -An -tu2 -j18 -N2 personal-agent | tr -d ' ')
case "$cpu/$elf" in
    x86_64/62|aarch64/183|arm64/183) ;;
    *) fail "安装包与本机架构 $cpu 不匹配，请换用对应的 Linux 版本。" ;;
esac
mkdir -p -- "$base" "$data/applications" "$HOME/.local/bin"
printf '%s\n' "$id" >"$base/.owned"
stage=$(mktemp -d "$base/.stage.XXXXXXXX")
cleanup() {
    rm -f -- "$stage/personal-agent" "$stage/mark.svg" "$stage/THIRD-PARTY.txt" "$stage/menu"
    rmdir -- "$stage" || true
}
trap cleanup EXIT
install -m 755 personal-agent "$stage/personal-agent"
install -m 644 mark.svg THIRD-PARTY.txt "$stage/"
exec_path=$(printf '%s' "$installed" | sed 's/%/%%/g')
cat >"$stage/menu" <<EOF
[Desktop Entry]
Type=Application
Name=个人助手
GenericName=Personal Agent
Exec="$exec_path"
Icon=$base/mark.svg
Terminal=false
Categories=Utility;
X-PersonalAgent=$id
Actions=Stop;

[Desktop Action Stop]
Name=退出桌面服务
Exec="$exec_path" --stop
EOF
chmod 644 "$stage/menu"
mv -fT -- "$stage/mark.svg" "$base/mark.svg"
mv -fT -- "$stage/THIRD-PARTY.txt" "$base/THIRD-PARTY.txt"
mv -fT -- "$stage/menu" "$menu"
mv -fT -- "$stage/personal-agent" "$installed"
if [ ! -e "$bin" ] && [ ! -L "$bin" ]; then ln -s "$installed" "$bin"; fi
printf '%s\n' '已安装。请从应用菜单打开「个人助手」。'
if [ -z "${DISPLAY-}${WAYLAND_DISPLAY-}" ]; then printf '无桌面时可运行 "%s" --headless\n' "$installed"; fi
