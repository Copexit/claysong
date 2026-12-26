// (RX_VK_DESC_STALE_EXACT: vk_draw.cpp prog_desc_memo_lookup) Whether a program descriptor memo entry built at destroy
// generation `since` still stands at `now`: every texture it resolved is still resolved (texture_still_resolved: none of
// them went, no kGoneAll in between). An entry with no texture still needs the kGoneAll check: the sentinel id below
// matches no texture, so the call answers only that. Test: tests/desc_stale_exact_test.cpp
#pragma once
#include <cstddef>
#include <cstdint>

namespace mkwvk {
constexpr uint32_t kDescStaleNoTex = 0xFFFFFFFEu;   // (never a creation number in practice; if it were, a miss: exact)
template <class StillResolved>
inline bool desc_entry_still_resolved(const uint32_t* ids, size_t n, uint64_t since, uint64_t now, StillResolved&& still) {
    if (since == now) return true;
    if (n == 0) return still(kDescStaleNoTex, since, now);
    for (size_t i = 0; i < n; i++)
        if (!still(ids[i], since, now)) return false;
    return true;
}
}  // namespace mkwvk
