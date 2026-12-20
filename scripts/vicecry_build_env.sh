#!/usr/bin/env bash
# ViceCry release build environment (sandbox helper, not part of the repo).
# Sources this file, then calls the build steps. Usage:
#   source scripts/vicecry_build_env.sh && build_runtime && build_launcher
# The build ID is the identity both executables must carry
# (`VICECRY-BUILD-ID:<commit12>-<yyyyMMddHHmmss>;`), set once for the run.

export REPO=/home/z/my-project/work/repo
export TOOLS=/home/z/my-project/work/tools
export LLVM_BIN="$TOOLS/root/usr/lib/llvm-19/bin"
# The prefix's clang-cl / lld-link load libclang-cpp / libLLVM from here,
# and dxc loads libdxcompiler.so from its own folder.
export LD_LIBRARY_PATH="$TOOLS/root/usr/lib/llvm-19/lib:$TOOLS/dxc${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export NSISDIR="$TOOLS/root/usr/share/nsis"
export MAKENSIS="$TOOLS/root/usr/bin/makensis"
export DXC="$TOOLS/dxc/dxc"
export PATH="$HOME/.cargo/bin:$LLVM_BIN:$HOME/.npm-global/bin:$PATH"
export RUSTUP_TOOLCHAIN=1.98.1

# One identity per run: 12 hex chars (a content-derived stand-in for the
# commit prefix) plus the UTC build timestamp, matching the release
# script's `<commit12>-<yyyyMMddHHmmss>` format.
vicecry_default_build_id() {
  local stamp hash
  stamp=$(date -u +%Y%m%d%H%M%S)
  hash=$( (cd "$REPO" && find . -path ./target -prune -o \
      -path ./launcher/src-tauri/target -prune -o -path ./launcher/node_modules -prune -o \
      -path ./launcher/dist -prune -o -type f \( -name '*.rs' -o -name '*.toml' -o -name '*.json' \
      -o -name '*.hlsl' -o -name '*.hlsli' -o -name '*.views' -o -name '*.interface' \
      -o -name '*.cbvs' -o -name '*.srvs' -o -name '*.tsrvs' -o -name '*.tuavs' -o -name '*.md' \) -print0 \
      | sort -z | xargs -0 sha256sum | sha256sum) | cut -c1-12)
  echo "${hash}-${stamp}"
}

export VICECRY_BUILD_ID="${VICECRY_BUILD_ID:-$(vicecry_default_build_id)}"
# 4 GB sandbox: thin LTO, four codegen units and no debug info keep the
# published optimization level inside the memory budget (the gpu crate
# alone wants more than the machine has at codegen-units=1).
export CARGO_PROFILE_RELEASE_LTO=${CARGO_PROFILE_RELEASE_LTO:-thin}
export CARGO_PROFILE_RELEASE_CODEGEN_UNITS=${CARGO_PROFILE_RELEASE_CODEGEN_UNITS:-4}
export CARGO_PROFILE_RELEASE_DEBUG=${CARGO_PROFILE_RELEASE_DEBUG:-false}
export RUSTFLAGS="-C target-cpu=x86-64-v3"

build_runtime() {
  (cd "$REPO" && cargo xwin build --release --locked -p vicecry \
    --target x86_64-pc-windows-msvc)
}

build_launcher() {
  (cd "$REPO/launcher" && pnpm install --frozen-lockfile && pnpm run build) || return 1
  (cd "$REPO/launcher/src-tauri" && \
    RUSTFLAGS="" cargo xwin build --release --locked \
    --target x86_64-pc-windows-msvc)
}
