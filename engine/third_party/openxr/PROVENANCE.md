# OpenXR headers

Khronos' OpenXR API headers, `openxr.h`, `openxr_platform.h` and `openxr_platform_defines.h`, OpenXR 1.1.65
(`XR_CURRENT_API_VERSION`), at the paths they have in <https://github.com/KhronosGroup/OpenXR-SDK> (`include/openxr/`).
Each says `SPDX-License-Identifier: Apache-2.0 OR MIT`, Copyright 2017-2026 The Khronos Group Inc.
`Apache-2.0.txt` is the first licence's text as <https://www.apache.org/licenses/LICENSE-2.0> has it.

The three headers are byte for byte those of the tag `release-1.1.65`, commit `24a1f2b92d212501a2b1b8d30ffd53abf55fcfa8`, LF
line endings included (git blob ids: `openxr.h` da41ddd77db24cb0fafc0b2d9a2461fcc2e582c2, `openxr_platform.h`
9de27ad14a934fe7a751416d2312b84e9b163e7c, `openxr_platform_defines.h` 79c5b2cfc2ff09d8afec806965c84ca27c5f090f).
Nothing else of the SDK is here: `gpu/vk/vk_headset.cpp` compiles against them for their types and loads the OpenXR loader
(`openxr_loader.dll`, `libopenxr_loader.so.1`) by name at run time.

local: Apache-2.0.txt

tree-sha256: 8ff2f7bfb4f085eb4f190c683ec352573c08f1f1f9b7ffc0fccff93381c3164e
