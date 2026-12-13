#!/usr/bin/env bash
# Run after npm run build. Use ZIG=/path/to/zig and QEMU=/path/to/qemu-aarch64
# for a cross-build on Linux x64.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ! -s apps/client/dist/index.html ]]; then
    echo 'Build the client first.' >&2
    exit 1
fi
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
printf -v CARGO_ENCODED_RUSTFLAGS '%s\x1f%s\x1f%s' \
    "--remap-path-prefix=$PWD=/source" \
    "--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo" \
    "--remap-path-prefix=$CARGO_TARGET_DIR=/build"
export CARGO_ENCODED_RUSTFLAGS
export ZIG="${ZIG:-zig}"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUNNER="${QEMU:-qemu-aarch64}"
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
for arch in aarch64 x86_64; do
    target="$arch-unknown-linux-musl"
    wrapper="$CARGO_TARGET_DIR/cc-$arch"
    mkdir -p "$CARGO_TARGET_DIR"
    # cc-rs can add another --target when it detects a clang-compatible compiler.
    cat >"$wrapper" <<'SH'
#!/usr/bin/env bash
set -eu
args=()
for item in "$@"; do
    if [[ $item != --target=* ]]; then args+=("$item"); fi
done
arch="${0##*/cc-}"
exec "$ZIG" cc -target "$arch-linux-musl" "${args[@]}"
SH
    chmod 755 "$wrapper"
    export "CC_${arch}_unknown_linux_musl=$wrapper"
    cargo build --release --locked --bin personal-agent --target "$target"
    if [[ ${1:-} == --test ]]; then
        cargo test --release --workspace --locked --target "$target"
    fi
done
