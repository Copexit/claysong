// Game-free check of the capabilities' name copy (gpu/vk/menu/caps_name.h): a long UTF-8 name is cut on a character's
// boundary, never inside one.
#include <cstdio>
#include <cstring>

#include "../menu/caps_name.h"

namespace {
int failures = 0;

void expect(const char* what, const char* got, const char* want) {
    if (std::strcmp(got, want) == 0) return;
    std::fprintf(stderr, "%s: got \"%s\", wanted \"%s\"\n", what, got, want);
    failures++;
}
}  // namespace

int main() {
    char b[8];
    mkwvk::caps_name(b, sizeof b, "Mic");
    expect("a short name whole", b, "Mic");
    mkwvk::caps_name(b, sizeof b, "Mikrofon");
    expect("ASCII cut at 7 bytes", b, "Mikrofo");
    // ("Микро": each Cyrillic letter two bytes; 7 bytes would end inside the fourth)
    mkwvk::caps_name(b, sizeof b, "\xD0\x9C\xD0\xB8\xD0\xBA\xD1\x80\xD0\xBE");
    expect("cut before a two-byte character, not inside it", b, "\xD0\x9C\xD0\xB8\xD0\xBA");
    // ("ab", a four-byte emoji, "cd": the emoji ends at byte 6, so 7 bytes keep it whole and one more letter)
    mkwvk::caps_name(b, sizeof b, "ab\xF0\x9F\x8E\xA4" "cd");
    expect("a four-byte character kept whole when it fits", b, "ab\xF0\x9F\x8E\xA4" "c");
    mkwvk::caps_name(b, sizeof b, "abcd\xF0\x9F\x8E\xA4");
    expect("a four-byte character that does not fit left out", b, "abcd");
    mkwvk::caps_name(b, sizeof b, nullptr);
    expect("none", b, "");
    if (failures) return 1;
    std::puts("caps_name: ok");
    return 0;
}
