# The signed header and the tar archive are added by sign.mjs.
set -eu
umask 077
case "$0" in /*) file=$0 ;; *) file=$PWD/$0 ;; esac
case "${1:---install}" in
    --install|--uninstall|--rollback) [ "$#" -le 1 ] || exit 2 ;;
    --extract) [ "$#" -eq 2 ] || exit 2 ;;
    *) printf '用法  sh %s [--install | --rollback | --uninstall | --extract 新目录]\n' "$0" >&2; exit 2 ;;
esac
stage=$(mktemp -d "${TMPDIR:-/tmp}/pa-client.XXXXXXXX")
cleanup() {
    rm -f -- "$stage/payload"
    for item in LICENSE COPYING THIRD-PARTY.txt README.txt app.svg install-chat.sh personal-agent-slint; do
        rm -f -- "$stage/linux/$item"
    done
    rmdir -- "$stage/linux" "$stage" 2>/dev/null || true
}
trap cleanup EXIT
tail -c __SIZE__ "$file" > "$stage/payload"
printf '%s  %s\n' __HASH__ "$stage/payload" | sha256sum -c --status - || {
    printf '安装文件不完整，请重新下载。\n' >&2
    exit 1
}
if [ "${1-}" = --extract ]; then
    mkdir -- "$2"
    tar -xzf "$stage/payload" -C "$2"
else
    tar -xzf "$stage/payload" -C "$stage"
    sh "$stage/linux/install-chat.sh" "$@"
fi
exit 0
