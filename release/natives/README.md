# Natives build recipe

The scripts that build the native files of the APK which the Gradle build does not: the files of `natives.tar.zst`
(`.github/workflows/android.yml` unpacks it). [licenses/PROVENANCE.md](../../licenses/PROVENANCE.md) lists every
file with its SHA-256 and license.

| Script | Builds |
|---|---|
| [build_natives.sh](build_natives.sh) | `libclaysong_vk.so`, `libclaysong_builder.so`, `libclaysong_game_shim.so`, the libadrenotools hooks, the runtime archives, and `natives.tar.zst` |
| [toolchain/scripts/build-llvm.sh](toolchain/scripts/build-llvm.sh) | `libllvm_exec.so`: clang, lld and llvm-ar 19.1.7 for the phone, one multicall executable |
| [toolchain/scripts/make-sysroot.sh](toolchain/scripts/make-sysroot.sh) | the C sysroot of the on-device toolchain, from the NDK |
| [toolchain/scripts/package.sh](toolchain/scripts/package.sh) | `assets/claysong-toolchain.zip` (called by `build_natives.sh`) |
| [toolchain/scripts/smoke.sh](toolchain/scripts/smoke.sh) | a host-side check of the built toolchain (optional) |

The toolchain scripts are derived from Recompia's `tools/android/ondevice/` scripts (GPL-3.0-or-later), see
[toolchain/NOTICE](toolchain/NOTICE) and [toolchain/THIRD_PARTY.md](toolchain/THIRD_PARTY.md) (both also ship inside
the zip).

## Order

```sh
export ANDROID_NDK_HOME=/path/to/ndk/28.2.13676358
# 1. the on-device compiler and its sysroot (once; a few hours)
D=/path/to/toolchain-work JOBS=6 release/natives/toolchain/scripts/build-llvm.sh
D=/path/to/toolchain-work release/natives/toolchain/scripts/make-sysroot.sh
# 2. everything else, and the tarball
DEPS=/path/to/deps ADRENO_SRC=/path/to/libadrenotools PREBUILT=/path/to/prebuilt \
  TOOLCHAIN_WORK=/path/to/toolchain-work WORK=/path/to/natives-work release/natives/build_natives.sh
```

The header of each script lists its variables. Every path is mapped to a neutral name in the outputs
(`-ffile-prefix-map`, `--remap-path-prefix`), and the tarball has fixed times, sorted names and numeric owners.

Two inputs are not built here: `libturnip_claysong.so` (Mesa Turnip, built from the source and patch that
PROVENANCE.md records) and `libadrenotools.so`, both copied from `PREBUILT`. The release's renderer was built with a
clang profile (`VK_PROFDATA`); without it the build has the same code, compiled without profile guidance.
