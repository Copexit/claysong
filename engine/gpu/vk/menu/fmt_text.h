// A text made from a printf format, for the lines the renderer still says itself (a status, a lock's reason, the
// bug report's and the pipeline share's words): English, as the log has them. The settings' texts are the game's.
#pragma once

#include <cstdarg>
#include <cstdio>
#include <string>

namespace mkwvk {
/// The format filled, as a string
inline std::string fmt_text(const char* fmt, ...) __attribute__((format(printf, 1, 2)));
inline std::string fmt_text(const char* fmt, ...) {
    char b[1024];
    va_list a;
    va_start(a, fmt);
    vsnprintf(b, sizeof b, fmt, a);
    va_end(a);
    return b;
}
} // namespace mkwvk
