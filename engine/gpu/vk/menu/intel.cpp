// The Insert menu's rows for Intel graphics (#1633), in the Debug tab's Developer section, shown only on Intel graphics on
// Windows, the one place IntelDriverGate holds the compiler (vk_internal.h): how many shaders Intel's compiler is given at
// once (a run's LONGSHOT_SET=system/developer:intel_shader_compiles=... holds it), and quick compute builds first (vk_draw.cpp compute_optimize). What the
// renderer asks of them (intel_compiles_side_by_side, intel_quick_compute) is here too.
#include "menu_module.h"

#include "intel_compiles.h"   // (intel_side_by_side_chosen)
#include "vk_internal.h"   // (dev: the device's vendor, model and driver)

#include <string>

namespace mkwvk {

/// (claysong) The Intel shader compiles row: Intel graphics on Windows, the only place IntelDriverGate holds the compiler.
/// Outside the anonymous namespace: vk_menu.cpp's menu_capabilities asks it too (LS_CAP_INTEL)
bool intel_compiler_row() {
#ifdef _WIN32
    return dev.props.vendorID == 0x8086;
#else
    return false;
#endif
}

// (what the renderer asks: vk_internal.h)
bool intel_compiles_side_by_side() {   // (the setting as the run started: it takes a restart. Asked once the device is made)
    return intel_side_by_side_chosen(settings_start().intel_shader_compiles, dev.props.deviceID, dev.props.driverVersion);
}
// (the shader preparation's graphics builds: Auto is side by side there from driver 101.9175 too, intel_compiles.h)
bool intel_prepare_side_by_side() {
    return intel_prepare_side_by_side_chosen(settings_start().intel_shader_compiles, dev.props.deviceID, dev.props.driverVersion);
}
// (Intel's Windows driver only, where the row shows: Mesa's ANV ignores DISABLE_OPTIMIZATION, same instructions, spills and
// compile time on an Iris Xe, its slow part register allocation at SIMD32)
bool intel_quick_compute() { return settings_now().intel_quick_compute_builds != 0 && intel_compiler_row(); }

} // namespace mkwvk
