#!/bin/sh
# Install for this user only. The data directory is never part of the payload.
set -eu
umask 077
fail() { printf '%s\n' "$*" >&2; exit 1; }
cd "$(dirname "$0")"
id=io.github.ann5t.personalagent
data=${XDG_DATA_HOME:-"$HOME/.local/share"}
config=${XDG_CONFIG_HOME:-"$HOME/.config"}
unit=$config/systemd/user/personal-agent.service
mode=${1-}
case "$mode" in
    ''|--choose|--desktop|--server|--connect|--upgrade|--uninstall|--reset) ;;
    *) fail "运行 ./install.sh --choose 选择安装方式。安装后运行 ~/personal-agent 管理。" ;;
esac
[ "$#" -le 1 ] || fail "请只选一种安装方式。连接码在提示后粘贴。"
case "$data" in /*) ;; *) fail "数据目录需要使用绝对路径。" ;; esac
case "$data" in *'='*|*'"'*|*'`'*|*'$'*|*'\'*) fail "数据目录包含桌面菜单不支持的符号。" ;; esac
if printf '%s' "$data" | LC_ALL=C grep -q '[[:cntrl:]]'; then fail "数据目录包含控制字符。"; fi
base=$data/$id
menu=$data/applications/$id.desktop
bin=$HOME/.local/bin/personal-agent
shortcut=$HOME/personal-agent
installed=$base/personal-agent
if [ "$mode" = --reset ]; then
    mode=--uninstall
    reset=yes
else
    reset=no
fi
if [ -L "$base" ] || [ -L "$menu" ]; then fail "安装位置已有链接，原文件已保留。"; fi
proxy=$base/https-proxy.env
if [ -L "$proxy" ] || { [ -e "$proxy" ] && { [ ! -f "$proxy" ] || ! grep -Fxq "# $id https proxy" "$proxy"; }; }; then
    fail "代理配置文件已被占用，原文件和服务已保留。"
fi
if [ -e "$base" ] && ! grep -Fxq "$id" "$base/.owned" 2>/dev/null; then
    fail "安装位置已有其他文件。原文件已保留。"
fi
if [ -e "$menu" ] && ! grep -Fxq "X-PersonalAgent=$id" "$menu" 2>/dev/null; then
    fail "菜单项已占用，原文件已保留。"
fi
if [ "$mode" != --uninstall ]; then
    sha256sum --status -c CONTENTS.sha256 || fail "文件不完整或已变化，请重新下载。"
    cpu=$(uname -m)
    elf=$(od -An -tu2 -j18 -N2 personal-agent | tr -d ' ')
    case "$cpu/$elf" in
        x86_64/62|aarch64/183|arm64/183) ;;
        *) fail "安装包与本机架构 $cpu 不匹配，请换用对应的 Linux 版本。" ;;
    esac
fi

# Never stop a running service until the new payload and installation paths are valid.
managed=false
if [ -f "$unit" ] && [ ! -L "$unit" ] && grep -Fxq "# $id" "$unit"; then
    managed=true
fi
if [ "$mode" = --choose ]; then
    [ -t 0 ] && [ -t 1 ] || fail "请在交互终端运行安装文件。"
    if [ -f "$base/.owned" ]; then
        printf '\n个人助手已安装。继续会保留项目、设置和设备授权。\n'
        printf '  1  更新或修复当前安装\n'
        if [ -x "$installed" ] && [ -f "$base/install.sh" ]; then
            printf '  2  管理已安装的版本\n'
        else
            printf '     选择 1 后即可用 ~/personal-agent 打开管理菜单。\n'
        fi
        printf '  0  退出\n请选择 > '
        IFS= read -r option || exit 0
        case "$option" in
            1) mode=--upgrade ;;
            2) [ -x "$installed" ] && [ -f "$base/install.sh" ] || fail "旧版没有管理菜单，请先选择 1 更新。"
               exec "$installed" --menu ;;
            0|'') exit 0 ;;
            *) fail "未进行更改。请重新选择菜单中的数字。" ;;
        esac
    else
        printf '\n个人助手  ·  选择这台设备的用途\n\n'
        printf '  1  作为主设备，保存项目，供手机和电脑连接\n'
        printf '  2  加入已有主设备，从另一台设备领取工作\n'
        printf '  3  使用桌面版，在本机浏览器中打开\n'
        printf '  0  退出\n请选择 > '
        IFS= read -r option || exit 0
        case "$option" in
            1) mode=--server ;;
            2) mode=--connect ;;
            3) mode=--desktop ;;
            0|'') exit 0 ;;
            *) fail "未进行更改。请重新选择菜单中的数字。" ;;
        esac
    fi
fi
upgrade=false
if [ "$mode" = --upgrade ]; then
    [ -f "$base/.owned" ] || fail "未找到以前的安装，请先运行安装文件。"
    upgrade=true
    if "$managed"; then mode=--server; else mode=--desktop; fi
fi
if [ "$mode" = --desktop ]; then mode=; fi
if [ "$mode" != --uninstall ] && { [ -e "$bin" ] || [ -L "$bin" ]; } && [ "$(readlink "$bin" || true)" != "$installed" ]; then
    fail "命令位置已被其他程序占用，原文件已保留。"
fi
case "$mode" in
    --server|--connect)
        [ -t 0 ] && [ -t 1 ] || fail "请在交互终端执行，连接码不会写到日志。"
        case "$config" in /*) ;; *) fail "配置目录需要使用绝对路径。" ;; esac
        if [ -L "$unit" ] || { [ -e "$unit" ] && ! "$managed"; }; then
            fail "personal-agent.service 已被其他程序占用，文件已保留。"
        fi
        if [ -z "${XDG_RUNTIME_DIR-}" ] || ! systemctl --user show-environment >/dev/null 2>&1; then
            fail "无法连接当前用户的 systemd。请用普通用户直接通过 SSH 登录，或按 README 的前台方式运行。"
        fi
        if ! "$managed" && systemctl --user cat personal-agent.service >/dev/null 2>&1; then
            fail "已有同名服务，请先核对其来源。"
        fi
        mkdir -p -- "$config/systemd/user"
        ;;
    '')
        if "$managed"; then fail "已安装后台服务，请沿用 ./install.sh --server 或 --connect 升级。"; fi
        ;;
esac

if [ "$reset" = yes ]; then
    [ -t 0 ] && [ -t 1 ] || fail "需要本人在终端确认。"
    [ -f "$base/.owned" ] && [ -f "$data/PersonalAgent/assistant.sqlite3" ] && [ ! -L "$data/PersonalAgent" ] || fail "未找到可安全移走的个人助手数据。"
    printf '这会移走所有记录、设置和授权。重新安装将从头设置。旧数据连同本机密钥放在原目录旁，请妥善保管。\n'
    printf '输入 RESET 确认，直接回车取消 > '
    IFS= read -r answer || exit 0
    [ "$answer" = RESET ] || { printf '已取消。\n'; exit 0; }
fi
if "$managed"; then
    systemctl --user stop personal-agent.service || fail "请先停止后台服务。"
fi
lock=$data/PersonalAgent/active.lock
if [ -f "$lock" ]; then
    exec 9<"$lock"
    flock -n 9 || fail "请先用 personal-agent --stop 退出桌面服务。终端服务请按 Ctrl+C 停止。"
fi
if [ "$mode" = --uninstall ]; then
    if [ ! -f "$base/.owned" ]; then fail "没有找到已安装的个人助手。"; fi
    if "$managed"; then
        systemctl --user disable personal-agent.service
        rm -f -- "$unit"
        systemctl --user daemon-reload
    fi
    if [ "$(readlink "$bin" || true)" = "$installed" ]; then rm -f -- "$bin"; fi
    if [ "$(readlink "$shortcut" || true)" = "$installed" ]; then rm -f -- "$shortcut"; fi
    if [ "$reset" = yes ]; then
        saved=$(mktemp -d "$data/PersonalAgent.saved.XXXXXXXX")
        mv -T -- "$data/PersonalAgent" "$saved/PersonalAgent"
        printf '旧数据已移到 %s/PersonalAgent，请勿分享。\n' "$saved"
    fi
    rm -f -- "$menu" "$installed" "$base/mark.svg" "$base/THIRD-PARTY.txt" "$base/install.sh" "$base/.owned" "$base/https-proxy.env"
    rmdir -- "$base" 2>/dev/null || true
    printf '%s\n' '已卸载。对话、资料和设置仍保留在本机。'
    exit 0
fi
mkdir -p -- "$base" "$data/applications" "$HOME/.local/bin"
printf '%s\n' "$id" >"$base/.owned"
stage=$(mktemp -d "$base/.stage.XXXXXXXX")
cleanup() {
    rm -f -- "$stage/personal-agent" "$stage/mark.svg" "$stage/THIRD-PARTY.txt" "$stage/install.sh" "$stage/menu"
    rmdir -- "$stage" || true
}
trap cleanup EXIT
install -m 755 personal-agent "$stage/personal-agent"
install -m 700 install.sh "$stage/install.sh"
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
mv -fT -- "$stage/install.sh" "$base/install.sh"
mv -fT -- "$stage/menu" "$menu"
mv -fT -- "$stage/personal-agent" "$installed"
if [ ! -e "$bin" ] && [ ! -L "$bin" ]; then ln -s "$installed" "$bin"; fi
if [ ! -e "$shortcut" ] && [ ! -L "$shortcut" ]; then
    ln -sT -- "$installed" "$shortcut" || true
fi
entry='~/.local/bin/personal-agent'
if [ "$(readlink "$shortcut" || true)" = "$installed" ]; then entry='~/personal-agent'; fi
printf '\n管理入口  %s\n可在终端发码、更新、备份和卸载，无需保留安装包。\n' "$entry"

if [ "$mode" = --server ] || [ "$mode" = --connect ]; then
    # RuntimeDirectory is private and systemd removes the ephemeral local URL on stop.
    # ExecStart uses the validated absolute path and does not rely on PATH.
    escaped_data=$(printf '%s' "$data" | sed 's/%/%%/g')
    service=$(mktemp "$config/systemd/user/.personal-agent.XXXXXXXX")
    cat >"$service" <<EOF
# $id
[Unit]
Description=Personal Agent

[Service]
Type=exec
UMask=0077
RuntimeDirectory=$id
RuntimeDirectoryMode=0700
Environment="XDG_DATA_HOME=$escaped_data"
EnvironmentFile=-$escaped_data/$id/https-proxy.env
ExecStartPre=/usr/bin/mkdir -p -m 0700 "%t/$id"
ExecStart="$exec_path" --headless --port 18741 --ready-file "%t/$id/session"
Restart=on-failure
RestartSec=5

[Install]
WantedBy=default.target
EOF
    mv -fT -- "$service" "$unit"
    # The old database lock was held during replacement.
    exec 9<&-
    systemctl --user daemon-reload
    if [ "$mode" = --server ] && [ ! -e "$base/https-proxy.env" ]; then
        "$installed" --offer-proxy || printf '%s\n' '代理未设置。稍后可从“服务与网络”配置。'
    fi
    systemctl --user enable --now personal-agent.service
    if [ "$(loginctl show-user "$(id -u)" -p Linger --value 2>/dev/null || true)" != yes ]; then
        printf '%s\n' '需要退出 SSH 后继续运行和开机启动时，执行 loginctl enable-linger "$USER"。'
    fi
    if "$upgrade"; then
        printf '已更新后台服务，原有配置已保留。\n'
        "$installed" --list-devices
    elif [ "$mode" = --server ]; then
        "$installed" --setup-server
    else
        "$installed" --join
    fi
    exit 0
fi
printf '%s\n' '已安装。请从应用菜单打开「个人助手」。'
if [ -z "${DISPLAY-}${WAYLAND_DISPLAY-}" ]; then printf '无桌面时可运行 "%s" --headless\n' "$installed"; fi
