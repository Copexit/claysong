# NVIDIA Streamline headers

NVIDIA Streamline 2.14.16's MIT-licensed headers that DLSS Frame Generation through Streamline compiles with
(`gpu/vk/vk_dlssg.cpp`'s; `gpu/vk/vk_dlssg_layer.cpp` is built with the same flags and includes none of them): the
six `vk_dlssg.cpp` includes (`sl.h`, `sl_consts.h`, `sl_dlss_g.h`, `sl_pcl.h`, `sl_reflex.h`, `sl_security.h`) and the
seven they include in turn (`sl_appidentity.h`, `sl_core_api.h`, `sl_core_types.h`, `sl_device_wrappers.h`,
`sl_result.h`, `sl_struct.h`, `sl_version.h`), in
`include/`, and the repository's licence, `license.txt`, at the same paths as in <https://github.com/NVIDIA-RTX/Streamline>,
commit `625db07d4bca5abc67d781c42af7e7fb0761f1b6` (the `v2.14.16` tag's).

Licence: MIT (`license.txt`, Copyright (c) 2023 NVIDIA CORPORATION). Eleven of the headers carry the same MIT notice
themselves. `sl_appidentity.h` and `sl_device_wrappers.h` carry no notice of their own, here as on upstream's `main`;
they are read as under the repository's `license.txt`, whose one exception names `sl_nvperf.h` and `sl_nvperf.dll`
(NVIDIA's Nsight Perf SDK licence). Streamline's other licence files cover its `external/` folders, none of these.

Only these headers are taken. Nothing else of Streamline is here: not `sl_nvperf.h`, not the rest of `include/`, and
never its runtime (`sl.interposer.dll`, its plugins, `nvngx_dlssg.dll`, `NvLowLatencyVk.dll`), which is under NVIDIA's
own licences: longshot-builder downloads it from the same release's zip on a player's PC, once the player accepted
those licences (`builder/crates/build-driver/src/runtimes.rs`, `SL_ZIP` and `SL_RUNTIME`), or a developer fetches it
with `scripts/fetch.py streamline`.

The files are upstream's, unmodified but for their line endings: upstream stores them with CRLF, and this repository
keeps text files with LF (`.gitattributes`). With CRLF put back they are upstream's files byte for byte: their SHA-256
are those of `scripts/sl_sdk.py`'s `BUILD` (`tests/test_sl_sdk.py` checks it), and their git blob ids:

| File | Upstream git blob |
|---|---|
| `license.txt` | 32b1654790d552e70194f70f9717f0eedfcb8f22 |
| `include/sl.h` | 27b01b61fb2b2fe08f9b1736c95a89a31198dc68 |
| `include/sl_appidentity.h` | d1179bae0b68afda393ef2dcfe0be03ff9d2281d |
| `include/sl_consts.h` | 15589e577df98edcbba1fcdb54e9b6cfbdc409b7 |
| `include/sl_core_api.h` | 26d9f617f365b1be7c5a788b664e8ef0f5e3c2fd |
| `include/sl_core_types.h` | a255f5c5e99aa1a3a1a8121c76b77f6e71ed1bb1 |
| `include/sl_device_wrappers.h` | 5804ccbd960a7704b274fe56a8e15fd780373e78 |
| `include/sl_dlss_g.h` | 67ba0a0505e4df314aeb9695f61ea3787dc26132 |
| `include/sl_pcl.h` | d7c26c93c5adc715eeaee285f9e613230ae9cb75 |
| `include/sl_reflex.h` | ad821fe648c151681d047014441fc112789df58a |
| `include/sl_result.h` | 8a844b68ff555c8c1ace7c45c3a8efc69c5754b3 |
| `include/sl_security.h` | db1d1255d98005ce25e9b9aa165d15e792dc26cd |
| `include/sl_struct.h` | 28af1aaec7d34b5f5ede067b893809605855fc88 |
| `include/sl_version.h` | dc3041ae8b4465b31aff6fc8103465655c82a623 |

A new Streamline release moves `scripts/sl_sdk.py` (`VERSION`, the zip's SHA-256 and its tables), `runtimes.rs`
(`SL_REPO`, `SL_ZIP`, `SL_RUNTIME`) and this folder together, as a deliberate refresh (`docs/dev/setup.md`, Upscaler
SDKs). Nothing in this folder is edited.

tree-sha256: 34cad38040494a009b9de88466b4072e974577f7341b45200aaa8a56ee062dc9
