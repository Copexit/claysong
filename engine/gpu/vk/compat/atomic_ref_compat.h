#pragma once
#include <atomic>
#include <charconv>
#include <cstdlib>
#include <string>
#include <system_error>
#include <type_traits>

#if defined(__ANDROID__)
namespace std {
inline from_chars_result from_chars(const char* first, const char* last, float& value,
                                    chars_format = chars_format::general) noexcept {
    std::string s(first, last);
    char* ep = nullptr;
    float v = std::strtof(s.c_str(), &ep);
    if (ep == s.c_str()) return {first, std::errc::invalid_argument};
    value = v;
    return {first + (ep - s.c_str()), std::errc{}};
}
inline from_chars_result from_chars(const char* first, const char* last, double& value,
                                    chars_format = chars_format::general) noexcept {
    std::string s(first, last);
    char* ep = nullptr;
    double v = std::strtod(s.c_str(), &ep);
    if (ep == s.c_str()) return {first, std::errc::invalid_argument};
    value = v;
    return {first + (ep - s.c_str()), std::errc{}};
}
} // namespace std
#endif

#if defined(__ANDROID__) && !defined(__cpp_lib_atomic_ref)
namespace std {
template <typename T>
class atomic_ref {
    T* ptr_;
public:
    explicit atomic_ref(T& obj) noexcept : ptr_(&obj) {}
    atomic_ref(const atomic_ref&) noexcept = default;
    atomic_ref& operator=(const atomic_ref&) = delete;

    T load(memory_order m = memory_order_seq_cst) const noexcept {
        return __atomic_load_n(ptr_, static_cast<int>(m));
    }
    void store(T v, memory_order m = memory_order_seq_cst) const noexcept {
        __atomic_store_n(ptr_, v, static_cast<int>(m));
    }
    T exchange(T v, memory_order m = memory_order_seq_cst) const noexcept {
        return __atomic_exchange_n(ptr_, v, static_cast<int>(m));
    }
    bool compare_exchange_strong(T& expected, T desired,
                                 memory_order succ = memory_order_seq_cst,
                                 memory_order fail = memory_order_seq_cst) const noexcept {
        return __atomic_compare_exchange_n(ptr_, &expected, desired, false,
                                           static_cast<int>(succ), static_cast<int>(fail));
    }
    bool compare_exchange_weak(T& expected, T desired,
                               memory_order succ = memory_order_seq_cst,
                               memory_order fail = memory_order_seq_cst) const noexcept {
        return __atomic_compare_exchange_n(ptr_, &expected, desired, true,
                                           static_cast<int>(succ), static_cast<int>(fail));
    }
    template <typename U = T, typename = enable_if_t<is_integral_v<U>>>
    U fetch_add(U v, memory_order m = memory_order_seq_cst) const noexcept {
        return __atomic_fetch_add(ptr_, v, static_cast<int>(m));
    }
    template <typename U = T, typename = enable_if_t<is_integral_v<U>>>
    U fetch_sub(U v, memory_order m = memory_order_seq_cst) const noexcept {
        return __atomic_fetch_sub(ptr_, v, static_cast<int>(m));
    }
    template <typename U = T, typename = enable_if_t<is_integral_v<U>>>
    U fetch_or(U v, memory_order m = memory_order_seq_cst) const noexcept {
        return __atomic_fetch_or(ptr_, v, static_cast<int>(m));
    }
    template <typename U = T, typename = enable_if_t<is_integral_v<U>>>
    U fetch_and(U v, memory_order m = memory_order_seq_cst) const noexcept {
        return __atomic_fetch_and(ptr_, v, static_cast<int>(m));
    }
    operator T() const noexcept { return load(); }
};
} // namespace std
#endif
