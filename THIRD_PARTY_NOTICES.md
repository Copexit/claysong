# Third-Party Notices

Claysong is licensed under the GNU General Public License v3.0 (see `LICENSE`). The APK also contains or is built
from the components below. Each keeps its own license; their full license texts are in `licenses/` (with `licenses/PROVENANCE.md` for the prebuilt native libraries) and
must also be reachable from the app (About screen) for the binary-only notices (MIT, BSD, Apache-2.0).

| Component | Shipped as | License | Upstream |
|---|---|---|---|
| Upstream recompiler engine (see `release/ATTRIBUTION.md`) | `libclaysong_vk.so`, `libclaysong_builder.so` | GPL-3.0-or-later (some files GPL-2.0-or-later, see SPDX headers) | git.magicbean.dev/MagicBeanDev/Longshot |
| Eden (shader recompiler, Android GPU integration) | compiled into `libclaysong_vk.so` | GPL-3.0-or-later | Eden emulator project |
| sirit (SPIR-V emitter) | compiled into `libclaysong_vk.so` | BSD-3-Clause source files; the folder carries Eden's AGPL-3.0 and GPL-3.0 files, treated as AGPL-3.0 (compatible with GPL-3.0, see `release/ATTRIBUTION.md`, License Notes) | sirit v1.0.5 with Eden's mesh shader patch |
| Mesa / Turnip Vulkan driver | `libturnip_claysong.so` | MIT (some Mesa files carry other permissive licenses) | gitlab.freedesktop.org/mesa/mesa, source commit and patch in `licenses/PROVENANCE.md` |
| libadrenotools and its hooks | `libadrenotools.so`, `libhook_impl.so`, `libmain_hook.so`, `libfile_redirect_hook.so`, `libgsl_alloc_hook.so` | BSD-2-Clause | github.com/bylaws/libadrenotools |
| LLVM libc++ (Android NDK) | `libc++_shared.so` | Apache-2.0 WITH LLVM-exception | android.googlesource.com (NDK r28c) |
| AMD FidelityFX (FSR API headers and shaders) | compiled into `libclaysong_vk.so` | MIT (the vendored headers are in the MIT section of AMD's SDK licence) | github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK |
| Snapdragon Game Super Resolution (SGSR) | shader in `libclaysong_vk.so` | BSD-3-Clause | github.com/SnapdragonStudios/snapdragon-gsr |
| Other engine third_party code (zstd, stb, SDL2, shaderc, glslang, SPIRV-Tools, opus, quickjs-ng, ...) | when linked into the Android build | see each `third_party/*/LICENSE*` in the engine source | see each directory's PROVENANCE |
| Game shim | `libclaysong_game_shim.so` | GPL-3.0-or-later | built from `launcher/claysong-android/src/main/cpp-shim/`, see `licenses/PROVENANCE.md` |
| LLVM 19.1.7 (clang, lld, llvm-ar as one multicall executable) | `libllvm_exec.so` (on-device toolchain) | Apache-2.0 WITH LLVM-exception | github.com/llvm/llvm-project, build in `licenses/PROVENANCE.md` |
| Android NDK r28c sysroot, clang resource headers, compiler-rt, libunwind, libc++ static archives | `assets/claysong-toolchain.zip` | BSD-2-Clause / BSD-3-Clause / Apache-2.0 (with LLVM-exception for the LLVM parts); Linux UAPI headers GPL-2.0-only WITH Linux-syscall-note | android.googlesource.com (NDK r28c), see `NOTICE.ndk` in the zip |
| Engine runtime archives (`libclaysong_rs.a`, `libclaysong_host.a`, `libclaysong_tp.a`) | `assets/claysong-toolchain.zip` | GPL-3.0-or-later (libopus and zstd parts BSD-3-Clause) | built from the engine source of the same release, see `licenses/PROVENANCE.md` |
| AndroidX, Material Components, Kotlin coroutines | Java/Kotlin code in the APK | Apache-2.0 | developer.android.com, github.com/Kotlin/kotlinx.coroutines |
| Fonts and art | APK resources | see `art/FONTS-AND-LICENSES.md` | |

Contributor credits for the upstream projects: `release/ATTRIBUTION.md`.

Thank you to everyone who built the projects above.
