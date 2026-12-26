// The DLSS 5 module's (gpu/vk/menu/dlss5.cpp) that the rest of the renderer uses: the settings handed to the renderer.
#pragma once

namespace mkwvk {
/// The DLSS 5 settings' values to the renderer (vk_dlss.h dlss_nr_publish), with RX_VK_DLSS_NR_DEBUG's view for this run and
/// the DLSS 5 model setting as the run started (it applies after a restart)
void dlss5_publish();
} // namespace mkwvk
