# Invoked by the installed executable with its absolute name in $0.
set -eu
umask 077
app=$0
install=$(dirname "$app")/install.sh
unit=personal-agent.service
managed="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/$unit"
has_service() {
    [ ! -L "$managed" ] && [ -f "$managed" ] && grep -Fxq '# io.github.ann5t.personalagent' "$managed"
}
read_choice() {
    printf '\n%s > ' "$1"
    IFS= read -r choice || exit 0
}
pause() { read_choice '回车返回'; }
run() { "$@" || printf '操作未完成。请检查上面的提示。\n'; }
service() {
    has_service || { printf '未安装后台服务。请先选择启动后台服务。\n'; return 1; }
    systemctl --user "$@" "$unit"
}
online() {
    if has_service && systemctl --user is-active --quiet "$unit"; then return 0; fi
    printf '后台服务未运行，请先到“服务与网络”启动。\n'
    return 1
}
devices() {
    while :; do
        printf '\n连接码与设备\n  1  生成连接码   每台自己的设备单独生成\n  2  查看已连接设备\n  3  移除设备\n  4  已连接设备的权限（在主服务上设置）\n  0  返回\n'
        read_choice '请选择'
        case "$choice" in
            1) run "$app" --connection-code ;;
            2) run "$app" --list-devices ;;
            3) run "$app" --list-devices; read_choice '粘贴要移除的设备编号，回车取消'
               [ -z "$choice" ] || run "$app" --remove-device "$choice" ;;
            4) run "$app" --client-access; continue ;;
            0|'') return ;;
            *) continue ;;
        esac
        pause
    done
}
network() {
    while :; do
        printf '\n服务与网络\n  1  查看连接状态与地址\n  2  启动后台服务\n  3  暂停后台服务\n  4  更改主服务地址或端口\n  5  加入已有主服务\n  6  停止其他设备访问\n  7  启用本机隔离计算\n  8  停用本机隔离计算\n  9  Clash 与联网检测\n  0  返回\n'
        read_choice '请选择'
        case "$choice" in
            1) if online; then run "$app" --list-devices; fi
               if has_service; then systemctl --user is-active "$unit" || true; fi ;;
            2) run service start ;;
            3) read_choice '会中断当前连接，确认暂停？[y/N]'
               case "$choice" in y|Y|是) run service stop ;; esac ;;
            4) if online; then run "$app" --change-address; fi ;;
            5) if online; then run "$app" --join; fi ;;
            6) if online; then run "$app" --stop-sharing; fi ;;
            7) if online; then run "$app" --enable-python; fi ;;
            8) if online; then run "$app" --disable-python; fi ;;
            9) run "$app" --proxy; continue ;;
            0|'') return ;;
            *) continue ;;
        esac
        pause
    done
}
transfer() {
    printf '\n备份与恢复\n  1  备份当前主服务到单个加密文件\n  2  从文件恢复到空白本机\n  0  返回\n'
    read_choice '请选择'
    case "$choice" in
        1) run "$app" --backup ;;
        2) run "$app" --restore ;;
        *) return ;;
    esac
    pause
}
update() {
    printf '\n当前版本  '; "$app" --version
    printf '  1  从 GitHub 检查并更新\n  2  使用已下载的 .run 安装包\n  0  返回\n'
    read_choice '请选择'
    case "$choice" in
        1) if "$app" --update; then pause; exec "$app" --menu; fi
           pause; return ;;
        2) ;;
        *) return ;;
    esac
    printf '下载对应架构的 .run 安装包后，填入文件路径。升级保留配置与项目。\n'
    printf 'https://github.com/Ann5t/personal-agent/releases\n'
    read_choice '安装包路径，回车返回'
    case "$choice" in
        '') return ;;
        '~/'*) choice="$HOME/${choice#??}" ;;
    esac
    if "$app" --update "$choice"; then pause; exec "$app" --menu; fi
    pause
}
uninstall() {
    printf '\n卸载个人助手\n  1  只卸载程序，下次安装沿用数据和设置\n  2  卸载并移走数据，下次安装重新设置\n  0  取消\n'
    read_choice '请选择'
    case "$choice" in
        1) read_choice '确认卸载并保留数据？[y/N]'
           case "$choice" in y|Y|是) exec /bin/sh "$install" --uninstall ;; esac ;;
        2) /bin/sh "$install" --reset || return 0
           if [ ! -f "$app" ]; then exit 0; fi ;;
    esac
}
case "${1-}" in
    --uninstall) uninstall; exit 0 ;;
esac
while :; do
    printf '\n个人助手  ·  %s\n' "$PA_VERSION"
    if has_service; then
        if systemctl --user is-active --quiet "$unit"; then
            printf '后台运行中\n'
            if [ "$(loginctl show-user "$(id -u)" -p Linger --value 2>/dev/null || true)" != yes ]; then
                printf '保持离线运行可用  loginctl enable-linger "$USER"\n'
            fi
        else
            printf '后台服务未运行\n'
        fi
        printf '\n  1  连接码与设备\n  2  服务与网络\n  3  备份与恢复\n'
    else
        printf '桌面版\n\n  1  打开桌面界面\n  2  退出桌面服务\n'
    fi
    printf '  4  更新软件\n  5  卸载\n  0  退出菜单\n'
    read_choice '请选择'
    case "$choice" in
        1) if has_service; then if online; then devices; else pause; fi
           else exec "$app" --desktop; fi ;;
        2) if has_service; then network; else run "$app" --stop; fi ;;
        3) if online; then transfer; else pause; fi ;;
        4) update ;;
        5) uninstall ;;
        0|'') exit 0 ;;
        *) printf '请输入菜单中的数字。\n' ;;
    esac
done
