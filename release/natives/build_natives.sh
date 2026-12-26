#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Builds the first-party natives of a Claysong release from the published engine tree, with no build path embedded,
# and packs natives.tar.zst (the tarball .github/workflows/android.yml unpacks into the APK). The recipe of the release
# builds; licenses/PROVENANCE.md lists every file it ships.
#   libclaysong_vk.so          renderer: NDK clang, -O3, the CPU flag below, the pinned shader stamp; PGO when VK_PROFDATA is set
#   libclaysong_builder.so     cargo --profile dist -p android-seed
#   libclaysong_game_shim.so   launcher/claysong-android/src/main/cpp-shim/claysong_game_shim.c of this repository
#   lib{hook_impl,main_hook,file_redirect_hook,gsl_alloc_hook}.so   bylaws/libadrenotools 8fae8ce (third party, BSD-2)
#   copied as-is from PREBUILT: libadrenotools.so, libturnip_claysong.so; from the NDK: libc++_shared.so
#   ondevice-toolchain/        runtime archives (host, tp, rs) + toolchain/scripts/package.sh (build-llvm.sh and
#                              make-sysroot.sh first, into TOOLCHAIN_WORK)
#
# Environment (defaults in brackets):
#   ENGINE           the published engine tree                                    [<repo>/engine]
#   APP              this repository's launcher/ folder                           [<repo>/launcher]
#   ANDROID_NDK_HOME Android NDK r28c (28.2.13676358)                             (required)
#   DEPS             third-party headers: spirv-headers/vulkan-sdk-1.4.341.0, vulkan-headers/v1.4.345,
#                    vulkanmemoryallocator/v3.3.0 (each with its include/)       (required)
#   ADRENO_SRC       a clean git clone of https://github.com/bylaws/libadrenotools at 8fae8ce, submodules included (required)
#   PREBUILT         a folder with libadrenotools.so and libturnip_claysong.so (licenses/PROVENANCE.md)    (required)
#   TOOLCHAIN_WORK   the D folder of toolchain/scripts/build-llvm.sh + make-sysroot.sh (required unless TOOLCHAIN=0)
#   VK_PROFDATA      the renderer's clang profile (used at build time, never shipped; unset: no PGO, same code paths)
#   WORK             objects, logs and the output                                 [./natives-work]
#   GLSLANG          glslangValidator for the generated SPIR-V headers            [glslangValidator]
#   RUST_TOOLCHAIN   rustup toolchain                                             [1.99.1]
#   JOBS             parallel compiles                                            [4]
#   TOOLCHAIN=0      skip the on-device toolchain; KEEP_TOOLCHAIN=<dir> ships an already-built one unchanged
# Re-run safe: deletes and rebuilds WORK/obj and WORK/natives.
set -euo pipefail

HERE=$(cd "$(dirname "$(readlink -f "$0")")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
ENGINE=$(cd "${ENGINE:-$REPO/engine}" && pwd)
APP=$(cd "${APP:-$REPO/launcher}" && pwd)
: "${ANDROID_NDK_HOME:?set ANDROID_NDK_HOME (NDK r28c)}" "${DEPS:?set DEPS}" "${ADRENO_SRC:?set ADRENO_SRC}" \
  "${PREBUILT:?set PREBUILT}"
NDKR=$ANDROID_NDK_HOME
WORK=${WORK:-$PWD/natives-work}
mkdir -p "$WORK"; WORK=$(cd "$WORK" && pwd)
GLSLANG=${GLSLANG:-glslangValidator}
RUST_TOOLCHAIN=${RUST_TOOLCHAIN:-1.99.1}
JOBS=${JOBS:-4}
BIN=$NDKR/toolchains/llvm/prebuilt/linux-x86_64/bin
CC=$BIN/clang; CXX=$BIN/clang++
SHADER_STAMP=0x0ccedf6c8354ull               # the release's pinned shader cache stamp
SRC=$WORK/src                                # a copy of ENGINE: the generated headers go there, not into ENGINE
OBJ=$WORK/obj; OUT=$WORK/natives; LOG=$WORK/logs
CARGO_HOME=${CARGO_HOME:-$HOME/.cargo}; RUSTUP_HOME=${RUSTUP_HOME:-$HOME/.rustup}
mkdir -p "$OBJ" "$LOG"

# every absolute path the compilers see, mapped to a neutral name
MAP="-ffile-prefix-map=$SRC=claysong -ffile-prefix-map=$APP=claysong-app -ffile-prefix-map=$DEPS=deps -ffile-prefix-map=$NDKR=ndk -ffile-prefix-map=$OBJ=obj -ffile-prefix-map=$ADRENO_SRC=libadrenotools -ffile-prefix-map=$WORK=build"

die() { echo "STOPPED: $*" >&2; exit 1; }
step() { echo; echo "=== $* ($(date +%T)) ==="; }
# run a compile in the background, at most $JOBS at once
pids=()
bg() { while [ "$(jobs -rp | wc -l)" -ge "$JOBS" ]; do sleep 0.1; done; "$@" & pids+=($!); }
waitall() { local f=0 p; for p in "${pids[@]}"; do wait "$p" || f=1; done; pids=(); [ $f -eq 0 ] || die "$1: a compile failed"; }

[ -f "$ENGINE/gpu/vk/vk_main.cpp" ] || die "ENGINE=$ENGINE is not the engine tree"
rm -rf "$SRC"; cp -a "$ENGINE" "$SRC"

# ---------------------------------------------------------------- generated SPIR-V headers (git-ignored, not published)
step "shaders (gen-shaders)"
( cd "$SRC" && CARGO_TARGET_DIR="$WORK/target" cargo "+$RUST_TOOLCHAIN" run -q --locked -j "$JOBS" -p gen-shaders -- all \
    --glslang "$(command -v "$GLSLANG")" --root "$SRC" ) > "$LOG/shaders.log" 2>&1 || die "gen-shaders ($LOG/shaders.log)"
echo "  headers: $(ls "$SRC"/gpu/vk/shaders/*_spv.h "$SRC"/gpu/vk/host_shaders/*_spv.h | wc -l)"

# ---------------------------------------------------------------- renderer
step "renderer libclaysong_vk.so"
V=$OBJ/vk; rm -rf "$V"; mkdir -p "$V"
printf '%s\n' "$SHADER_STAMP" > "$V/.shader_stamp"
CPU_FLAG="-march=armv8.2-a+lse+rcpc+dotprod"
CF="--target=aarch64-linux-android30 $CPU_FLAG -O2 -fPIC -D_GNU_SOURCE -DA64_RUNTIME -Wno-everything $MAP -I$SRC/host/posix -I$SRC/host -I$SRC/builder/rt -I$SRC/gpu/vk"
VF="--target=aarch64-linux-android30 $CPU_FLAG -fPIC -D_GNU_SOURCE -std=c++20 -O3 -g0 -DNDEBUG -Wno-everything $MAP -DVK_NO_PROTOTYPES -DMKWVK_BUILDING -DCLAYSONG_SHADER_STAMP=$SHADER_STAMP -DCLAYSONG_VERSION=\"claysong-0.1\" -include atomic_ref_compat.h -include algorithm -include cstdio -include cstdlib -include cstring -include functional -include string -include vector -I$SRC/host/posix -I$SRC/gpu/vk/compat -I$SRC/gpu/compat -I$SRC/gpu/vk/eden -I$SRC/gpu/third_party/suyu -I$SRC/gpu/vk/sirit/include -I$SRC/gpu/vk/sirit/src -I$DEPS/spirv-headers/vulkan-sdk-1.4.341.0/include -I$DEPS/spirv-headers/vulkan-sdk-1.4.341.0/include/spirv/unified1 -I$DEPS/vulkan-headers/v1.4.345/include -I$DEPS/vulkanmemoryallocator/v3.3.0/include -I$SRC/gpu/vk -I$SRC/third_party/zbic -I$SRC/third_party/reshade_fx/include -I$SRC/third_party/stb -I$SRC/third_party/stb_image"
VF_PGO=""
[ -z "${VK_PROFDATA:-}" ] || VF_PGO="-fprofile-instr-use=$VK_PROFDATA -Wno-profile-instr-unprofiled -Wno-profile-instr-out-of-date"
G=$SRC/gpu/vk
o_of() { local r=${1#$G/}; r=${r#$SRC/}; r=${r//\//_}; echo "$V/vk_${r%.*}.o"; }
# profiled set: gpu/vk/*.cpp but vk_headset and the MSVC-only vk_ngx_msvc_rt, menu/ but pipeline_list, reshade/, texdecode/
for f in "$G"/*.cpp "$G"/menu/*.cpp "$G"/reshade/*.cpp "$G"/texdecode/*.cpp; do
  case "${f#$G/}" in vk_headset.cpp|vk_ngx_msvc_rt.cpp|menu/pipeline_list.cpp) continue ;; esac
  o=$(o_of "$f")
  case "$f" in "$G"/menu/*) o="$V/vk_menu_$(basename "${f%.cpp}").o" ;; "$G"/texdecode/*) o="$V/vk_texdecode_$(basename "${f%.cpp}").o" ;; esac
  bg "$CXX" $VF $VF_PGO -I"$SRC/third_party/reshade_fx/source" -c "$f" -o "$o"
done
# unprofiled set
bg "$CXX" $VF -c "$G/vk_headset.cpp" -o "$V/vk_vk_headset.o"
bg "$CXX" $VF -c "$G/menu/pipeline_list.cpp" -o "$V/vk_menu_pipeline_list.o"
while IFS= read -r f; do bg "$CXX" $VF -c "$f" -o "$(o_of "$f")"; done < <(find "$G/eden/shader_recompiler" "$G/sirit/src" -name '*.cpp' | sort)
for f in "$SRC"/third_party/reshade_fx/source/effect_*.cpp; do
  b=$(basename "${f%.cpp}"); bg "$CXX" $VF -c "$f" -o "$V/vk_reshade_vendor_${b#effect_}.o"
done
bg "$CC" $CF -c "$SRC/host/posix/win32_posix.c" -o "$V/vk_posix_win32_posix.o"
# (zstd.c without _GNU_SOURCE: with it the dictionary builder calls qsort_r, which bionic lacks; hidden but its API)
bg "$CC" --target=aarch64-linux-android30 $CPU_FLAG -O2 -fPIC -fvisibility=hidden -Wno-everything $MAP -c "$SRC/third_party/zbic/zstd.c" -o "$V/vk_zstd.o"
# (the Android build has no UI font blobs: empty ones)
cat > "$V/ui_fonts_stub.cpp" <<'EOF'
extern const unsigned claysong_font_body_size = 0;
extern const unsigned claysong_font_strong_size = 0;
extern const unsigned claysong_font_heading_size = 0;
extern const unsigned char claysong_font_body[1] = {0};
extern const unsigned char claysong_font_strong[1] = {0};
extern const unsigned char claysong_font_heading[1] = {0};
EOF
bg "$CXX" $VF -c "$V/ui_fonts_stub.cpp" -o "$V/vk_ui_fonts.o"
waitall renderer
echo "  objects: $(ls "$V"/*.o | wc -l)"
"$CXX" --target=aarch64-linux-android30 -shared -fuse-ld=lld -Wl,-z,max-page-size=16384 -Wl,--no-undefined -static-libstdc++ \
  "$V"/*.o -llog -ldl -lm -o "$OBJ/libclaysong_vk.so"
"$BIN/llvm-strip" --strip-debug -o "$OBJ/libclaysong_vk.stripped.so" "$OBJ/libclaysong_vk.so"

# ---------------------------------------------------------------- game shim
step "libclaysong_game_shim.so"
"$CC" --target=aarch64-linux-android30 -O2 -fPIC -shared -fuse-ld=lld -Wl,-z,max-page-size=16384 -Wl,-z,now $MAP \
  "$APP/claysong-android/src/main/cpp-shim/claysong_game_shim.c" -landroid -llog -ldl -o "$OBJ/libclaysong_game_shim.so"

# ---------------------------------------------------------------- adrenotools hooks
step "adrenotools hooks"
A=$OBJ/adrenotools; rm -rf "$A"; mkdir -p "$A"
[ "$(git -C "$ADRENO_SRC" rev-parse HEAD)" = 8fae8ce254dfc1344527e05301e43f37dea2df80 ] || die "adrenotools not at 8fae8ce"
[ -z "$(git -C "$ADRENO_SRC" status --porcelain --ignore-submodules=none)" ] || die "adrenotools source has local changes"
cp -a "$ADRENO_SRC" "$A/src"; rm -rf "$A/src/.git" "$A/src/lib/linkernsbypass/.git"
AMAP="-ffile-prefix-map=$A/src=libadrenotools -ffile-prefix-map=$A/build=build -ffile-prefix-map=$NDKR=ndk"
cmake -S "$A/src" -B "$A/build" -DCMAKE_TOOLCHAIN_FILE="$NDKR/build/cmake/android.toolchain.cmake" -DANDROID_ABI=arm64-v8a \
  -DANDROID_PLATFORM=android-30 -DANDROID_STL=c++_shared -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=ON \
  -DCMAKE_C_FLAGS="$AMAP" -DCMAKE_CXX_FLAGS="$AMAP" > "$LOG/adrenotools-configure.log" 2>&1 || die "adrenotools configure"
cmake --build "$A/build" -j "$JOBS" --target hook_impl main_hook file_redirect_hook gsl_alloc_hook > "$LOG/adrenotools-build.log" 2>&1 \
  || die "adrenotools build ($LOG/adrenotools-build.log)"

# ---------------------------------------------------------------- builder (Rust)
step "libclaysong_builder.so (cargo dist, android-seed)"
RMAP="--remap-path-prefix=$WORK=build --remap-path-prefix=$SRC=claysong --remap-path-prefix=$CARGO_HOME/registry/src=cargo --remap-path-prefix=$CARGO_HOME/git/checkouts=cargo-git --remap-path-prefix=$RUSTUP_HOME=rustup"
( cd "$SRC" && env -u CLAYSONG_MARK_BYTEMAP CARGO_TARGET_DIR="$WORK/target" \
    CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$BIN/aarch64-linux-android30-clang" \
    CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="$RMAP" \
    CC_aarch64_linux_android="$BIN/aarch64-linux-android30-clang" AR_aarch64_linux_android="$BIN/llvm-ar" \
    CFLAGS_aarch64_linux_android="$MAP -ffile-prefix-map=$CARGO_HOME/registry/src=cargo -ffile-prefix-map=$WORK/target=target" \
    cargo "+$RUST_TOOLCHAIN" build --locked -j "$JOBS" --profile dist --target aarch64-linux-android -p android-seed ) \
  > "$LOG/builder.log" 2>&1 || die "builder ($LOG/builder.log)"

if [ "${TOOLCHAIN:-1}" = 1 ]; then   # (TOOLCHAIN=0: the jniLibs only)
: "${TOOLCHAIN_WORK:?set TOOLCHAIN_WORK (the D folder of toolchain/scripts/build-llvm.sh and make-sysroot.sh)}"
# ---------------------------------------------------------------- on-device toolchain: runtime archives
# libclaysong_host.a: the engine's host objects, linked into the game library the phone builds
step "runtime: libclaysong_host.a, libclaysong_tp.a"
RT=$OBJ/runtime; H=$OBJ/host; TPO=$OBJ/tp; rm -rf "$RT" "$H" "$TPO"; mkdir -p "$RT" "$H" "$TPO"
HOST_SRCS="posix/audio_android.c audio_output_devices.c audio_source.c background_pause.c builder_channel.c
 android/claysong_android_entry.c code_warm.c control.c posix/display_android.c fullscreen_monitor.c game_call.c game_guest.c
 game_host.c game_module.c guest_profile.c hos_ab.c hos_chain.c hos_close.c hos_crash_record.c hos_crash_test.c
 hos_file_linux.c hos_file_windows.c hos_hostcall.c hos_main.c hos_mem.c hos_report_run.c hos_sdl.c hos_setjmp.c hos_svc.c
 hos_thread.c hos_zstd.c input_movie.c posix/linux_stubs.c mark_bitmap.c mingw_msvc_shims.c mkw_glue.c mod_watch.c
 mouse_native.c msvc_oldnames.c net_engine.c net_connection.c nn_applet.c nn_audio.c nn_audio_in.c nn_codec.c nn_diag.c
 nn_fs.c nn_gs.c nn_hid.c nn_libc.c nn_nfp.c nn_os_sync.c nn_syncpt.c nn_vi.c nn_video_android.c nvdrv.c nvn_layout.c
 nvn_native.c options_path.c pad_mods.c pad_sdl.c pad_speaker.c posix/prof.c profiling.c prompts_binds.c prompts_cache.c
 prompts.c prompts_face.c prompts_sizes.c record_tour.c restbl.c re_watch.c romfs.c romfs_index.c rumble_renhdrum.c
 rx_backend.c sandbox_linux.c sandbox_windows.c slow_frames.c start_timeline.c version.c posix/win32_posix.c
 windows_stop.c zs.c"
for f in $HOST_SRCS; do
  bg "$CC" $CF -I"$SRC/third_party/zstd/lib" -I"$SRC/third_party/opus/include" -c "$SRC/host/$f" -o "$H/$(basename "$f").o"
done
# libclaysong_tp.a: libopus 1.5.2 and zstd's decoder, with the flags of the tree's own build plan
# (builder/crates/build-compile/src/plan.rs)
O=$SRC/third_party/opus; Z=$SRC/third_party/zstd/lib
TPF="--target=aarch64-linux-android30 $CPU_FLAG -fPIC -O2 -g0 -Wno-everything $MAP"
for r in $(cat "$O/sources.txt"); do
  o=${r%.c}; bg "$CC" $TPF -DOPUS_BUILD -DUSE_ALLOCA -DHAVE_LRINTF -DHAVE_LRINT -I"$O/include" -I"$O/celt" -I"$O/silk" \
    -I"$O/silk/float" -I"$O/src" -c "$O/$r" -o "$TPO/opus_${o//\//_}.o"
done
for r in common/debug.c common/entropy_common.c common/error_private.c common/fse_decompress.c common/xxhash.c \
         common/zstd_common.c decompress/huf_decompress.c decompress/zstd_ddict.c decompress/zstd_decompress.c \
         decompress/zstd_decompress_block.c; do
  b=$(basename "${r%.c}"); bg "$CC" $TPF -DNDEBUG -DZSTD_DISABLE_ASM -DZSTD_LEGACY_SUPPORT=0 -DZSTD_MULTITHREAD=0 -c "$Z/$r" -o "$TPO/zstd_$b.o"
done
waitall runtime
echo "  host objects: $(ls "$H"/*.o | wc -l), tp objects: $(ls "$TPO"/*.o | wc -l)"
(cd "$H" && "$BIN/llvm-ar" rcsD "$RT/libclaysong_host.a" $(ls *.o | LC_ALL=C sort))
(cd "$TPO" && "$BIN/llvm-ar" rcsD "$RT/libclaysong_tp.a" $(ls *.o | LC_ALL=C sort))

# libclaysong_rs.a: the game crates (cargo --profile game -p claysong-rs)
step "runtime: libclaysong_rs.a (cargo game, claysong-rs)"
( cd "$SRC" && CARGO_TARGET_DIR="$WORK/target" RUSTUP_TOOLCHAIN="$RUST_TOOLCHAIN" \
    CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$BIN/aarch64-linux-android30-clang" \
    CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="$RMAP" \
    CC_aarch64_linux_android="$BIN/aarch64-linux-android30-clang" CXX_aarch64_linux_android="$BIN/aarch64-linux-android30-clang++" \
    AR_aarch64_linux_android="$BIN/llvm-ar" \
    CFLAGS_aarch64_linux_android="$MAP -ffile-prefix-map=$CARGO_HOME/registry/src=cargo -ffile-prefix-map=$WORK/target=target" \
    CXXFLAGS_aarch64_linux_android="$MAP -ffile-prefix-map=$CARGO_HOME/registry/src=cargo -ffile-prefix-map=$WORK/target=target" \
    cargo build --locked -j "$JOBS" --profile game -p claysong-rs --target aarch64-linux-android ) \
  > "$LOG/rs.log" 2>&1 || die "claysong-rs ($LOG/rs.log)"
cp "$WORK/target/aarch64-linux-android/game/libclaysong_rs.a" "$RT/"

# ---------------------------------------------------------------- on-device toolchain: package (no PGO profile)
step "toolchain package"
TCW=$TOOLCHAIN_WORK
TD=$OBJ/tc; rm -rf "$TD"; mkdir -p "$TD/llvm/bin" "$TD/stage/toolchain"
cp "$TCW/llvm/bin/llvm" "$TD/llvm/bin/llvm"
cp -a "$TCW/stage/toolchain/sysroot" "$TCW/stage/toolchain/lib" "$TCW/stage/toolchain/NOTICE.ndk" "$TD/stage/toolchain/"
( unset PGO; D="$TD" OUT="$OBJ/toolchain-out" RUNTIME="$RT" TREE="$SRC" ANDROID_NDK_HOME="$NDKR" \
    bash "$HERE/toolchain/scripts/package.sh" ) > "$LOG/package.log" 2>&1 || die "package.sh ($LOG/package.log)"
[ ! -e "$TD/stage/toolchain/pgo" ] || die "pgo/ in the toolchain"

fi

# ---------------------------------------------------------------- assemble
step "assemble natives/"
rm -rf "$OUT"; J=$OUT/jniLibs/arm64-v8a; mkdir -p "$J"
cp "$OBJ/libclaysong_vk.stripped.so" "$J/libclaysong_vk.so"
cp "$OBJ/libclaysong_game_shim.so" "$J/"
cp "$WORK/target/aarch64-linux-android/dist/libclaysong_builder.so" "$J/"
for h in hook_impl main_hook file_redirect_hook gsl_alloc_hook; do
  f=$(find "$A/build" -name "lib$h.so" | head -1); [ -n "$f" ] || die "no lib$h.so"
  "$BIN/llvm-strip" --strip-debug -o "$J/lib$h.so" "$f"
done
cp "$PREBUILT/libadrenotools.so" "$PREBUILT/libturnip_claysong.so" "$J/"
[ "${TOOLCHAIN:-1}" = 1 ] && cp -a "$OBJ/toolchain-out" "$OUT/ondevice-toolchain"
if [ "${TOOLCHAIN:-1}" != 1 ] && [ -n "${KEEP_TOOLCHAIN:-}" ]; then cp -a "$KEEP_TOOLCHAIN" "$OUT/ondevice-toolchain"; fi
cp "$NDKR/toolchains/llvm/prebuilt/linux-x86_64/sysroot/usr/lib/aarch64-linux-android/libc++_shared.so" "$J/"
for bad in libturnip.so libturnip26.so libclaysong.so; do [ ! -e "$J/$bad" ] || die "$bad must not ship"; done
# reproducible tarball: fixed times, sorted names, numeric owner
find "$OUT" -exec touch -h -d @1700000000 {} +
(cd "$OUT" && tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@1700000000 -cf - .) | zstd -19 -q -f -o "$WORK/natives.tar.zst"
(cd "$WORK" && sha256sum natives.tar.zst > natives.tar.zst.sha256)
cat "$WORK/natives.tar.zst.sha256"
(cd "$OUT" && find . -type f | LC_ALL=C sort | xargs sha256sum)
echo "DONE $(date +%T)"
