// (claysong) The Insert menu's languages (vk_menu_i18n.h): the Menu language row's list and the game's language. The
// translations are the menu system mod's (game/mods/menu/strings/<lang>.json, claysong/i18n): the renderer gives every
// text in English and the language's code (LsRendererStatus.menu_lang), so tr is the text itself
// here.
#include "vk_menu_i18n.h"

#include <algorithm>
#include <cctype>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <mutex>
#include <string_view>
#include <unordered_map>
#include <vector>

#include "vk_menu.h"
#include "vk_paths.h"

namespace mkwvk::i18n {

const char* (*played_language)() = nullptr;

namespace {
struct Lang {
    const char* code;   // (the game's: a game language of this code, or of its first part, picks it with Auto)
    const char* name;   // (its own)
};
/// The menu's languages: those game/mods/menu/strings/ has, and English
constexpr Lang kLangs[] = {
    {"en", "English"},          {"pt-BR", "Português (Brasil)"}, {"es-419", "Español (Latinoamérica)"},
    {"es", "Español (España)"}, {"fr", "Français"},              {"de", "Deutsch"},
    {"it", "Italiano"},         {"nl", "Nederlands"},            {"pl", "Polski"},
    {"ru", "Русский"},          {"ja", "日本語"},                 {"ko", "한국어"},
    {"zh-Hans", "简体中文"},      {"zh-Hant", "繁體中文"},
};
constexpr int kLangCount = sizeof kLangs / sizeof kLangs[0];
}  // namespace

namespace {
struct GameLang {
    const char* code;
    const char* name;
};
constexpr GameLang kGameLangs[] = {
    {"en-US", "English (US)"}, {"en-GB", "English (UK)"}, {"fr", "Français (France)"}, {"fr-CA", "Français (Canada)"},
    {"de", "Deutsch"}, {"it", "Italiano"}, {"es", "Español (España)"}, {"es-419", "Español (Latinoamérica)"},
    {"pt-BR", "Português (Brasil)"}, {"nl", "Nederlands"}, {"pl", "Polski"}, {"ru", "Русский"}, {"ja", "日本語"},
    {"ko", "한국어"}, {"zh-Hans", "简体中文"}, {"zh-Hant", "繁體中文"}};
constexpr int kGameLangCount = sizeof kGameLangs / sizeof kGameLangs[0];
/// The names the Language rows showed with letters past Latin (a lead byte from U+0280 on: Cyrillic, Hangul, kana, Han), for
/// names_shown_since: each seen once (by the tables' pointers, which live for the process), handed out once
std::mutex shown_mu;
std::vector<const char*> shown_seen;
std::vector<std::pair<std::string, std::string>> shown_new;
void shown(const char* code, const char* name) {
    bool latin = true;
    for (const char* p = name; *p; p++) latin &= (unsigned char)*p < 0xCA;
    if (latin) return;
    std::lock_guard<std::mutex> lock(shown_mu);
    if (std::find(shown_seen.begin(), shown_seen.end(), name) != shown_seen.end()) return;
    shown_seen.push_back(name), shown_new.emplace_back(code, name);
}
bool same_code(const std::string& a, const char* b) {   // (as host/nn_applet.c: pt-br is pt-BR)
    const size_t n = strlen(b);
    if (a.size() != n) return false;
    for (size_t i = 0; i < n; i++)
        if (tolower((unsigned char)a[i]) != tolower((unsigned char)b[i])) return false;
    return true;
}
/// The game's own spelling of a code the game has, any case; "" for one it has not
std::string known_code(const std::string& code) {
    for (const GameLang& g : kGameLangs)
        if (same_code(code, g.code)) return g.code;
    return "";
}
std::string language_txt() {
    const std::string path = game_module_string();
    return path.substr(0, path.find_last_of("\\/") + 1) + (organized_game() ? "config/language.txt" : "language.txt");
}
/// language.txt's language, as host/nn_applet.c reads it: its first line that is not blank or a comment and holds a code the
/// game has (a stray line is passed over); "" when none does
std::string read_language_txt() {
    std::string found;
    if (FILE* f = fopen(language_txt().c_str(), "r")) {
        char line[128];
        while (found.empty() && fgets(line, sizeof line, f)) {
            std::string l(line);
            if (l.compare(0, 3, "\xEF\xBB\xBF") == 0) l.erase(0, 3);   // (a BOM: Notepad's UTF-8)
            const size_t a = l.find_first_not_of(" \t");
            if (a == std::string::npos || l[a] == '#' || l[a] == '\r' || l[a] == '\n') continue;
            found = known_code(l.substr(a, l.find_first_of(" \t\r\n", a) - a));
        }
        fclose(f);
    }
    return found;
}
/// A code's language the game has, any case: itself, else its code with the last subtags taken off (a mod's game
/// language, en-US-x-retold: en-US), else "". Only the text up to the first blank counts
std::string played_code(std::string v) {
    v.erase(std::min(v.size(), v.find_first_of(" \t\r\n")));
    for (std::string k = known_code(v); ; k = known_code(v)) {
        if (!k.empty()) return k;
        const size_t dash = v.find_last_of('-');
        if (dash == std::string::npos) return "";
        v.erase(dash);
    }
}
/// The settings' Game language as the run started (the player's choice: the Game language row's, or the launcher's for the
/// profile), when it is one of the game's; "" otherwise (none chosen, or a game language a mod adds: played_language)
std::string settings_language() {
    // (the game's setting as the run started: its place in the game's languages plus one, 0 none chosen; the same order as
    // kGameLangs, longshot-game options_store.rs GAME_LANGUAGES)
    const int v = settings_start().game_language;
    // (past them, a game language a mod adds, the row keeps as it is: the language it is played in is the host's,
    // played_language)
    return v >= 1 && v <= kGameLangCount ? kGameLangs[v - 1].code : "";
}
/// The language the game runs in, read once (host/nn_applet.c's rule): HOS_LANGUAGE, else the settings' game_language, else
/// a language.txt a build from before left (the next build moves one into the settings: build-driver folder.rs), any case, English
/// (US) when none names one the game has. It changes only with a restart, so the menu's Auto stays on it
const std::string& game_language_started() {
    // (the host's once it chose it: a game language a mod adds is played in its base, which no snapshot value says)
    static std::once_flag host_once;
    static std::string host_lang;
    if (const char* played = played_language ? played_language() : nullptr; played && *played) {
        std::call_once(host_once, [played] { host_lang = played_code(played); });
        if (!host_lang.empty()) return host_lang;
    }
    static const std::string lang = [] {
        const char* env = getenv("HOS_LANGUAGE");
        std::string want = env ? played_code(env) : settings_language();
        if (!env && want.empty()) want = read_language_txt();
        return want.empty() ? std::string("en-US") : want;
    }();
    return lang;
}
/// The player's choice of language as the settings keep it: "" until there is one (the settings had none at the start and the
/// Game language row was not changed)
std::string& game_language_chosen() {
    static std::string lang = settings_language();
    return lang;
}
/// The game's language at its next start while the settings hold none: that of a language.txt a build from before left,
/// else the one it runs in. Read once: the Game language row asks for its language at each change
const std::string& game_language_built() {
    static const std::string lang = [] {
        const std::string txt = read_language_txt();
        return txt.empty() ? game_language_started() : txt;
    }();
    return lang;
}
/// The game's language at its next start, the Game language row's: the choice, else the build's (game_language_built)
const std::string& game_language_next() {
    return game_language_chosen().empty() ? game_language_built() : game_language_chosen();
}
}  // namespace

const std::string& game_language() { return game_language_started(); }
int game_lang_count() { return kGameLangCount; }
const char* game_lang_code(int index) { return kGameLangs[std::clamp(index, 0, kGameLangCount - 1)].code; }
const char* game_lang_name(int index) {
    const GameLang& g = kGameLangs[std::clamp(index, 0, kGameLangCount - 1)];
    shown(g.code, g.name);
    return g.name;
}
std::vector<std::pair<std::string, std::string>> names_shown_since() {
    std::lock_guard<std::mutex> lock(shown_mu);
    return std::exchange(shown_new, {});
}
int game_lang_index() {
    const std::string& next = game_language_next();   // (no file read: each frame asks)
    for (int i = 0; i < kGameLangCount; i++)
        if (same_code(next, kGameLangs[i].code)) return i;
    return 0;
}
bool set_game_language(int index) {
    if (index < 0 || index >= kGameLangCount) return false;
    game_language_chosen() = kGameLangs[index].code;
    return true;
}

int lang_now() {
    if (const int menu_lang = settings_now().menu_language; menu_lang > 0) return std::clamp(menu_lang - 1, 0, kLangCount - 1);
    // (Auto: the language the game runs in (not the Game language row's next one), its code, else its first part (fr-CA: fr,
    // en-GB: en), else English)
    static const int started = [] {
        const std::string& code = game_language();
        for (int i = 0; i < kLangCount; i++)
            if (same_code(code, kLangs[i].code)) return i;
        const std::string first = code.substr(0, code.find('-'));
        for (int i = 0; i < kLangCount; i++)
            if (same_code(first, kLangs[i].code)) return i;
        return 0;
    }();
    return started;
}
const char* lang_code() { return kLangs[lang_now()].code; }

int lang_count() { return kLangCount; }
const char* lang_name(int index) {
    const Lang& l = kLangs[std::clamp(index, 0, kLangCount - 1)];
    shown(l.code, l.name);
    return l.name;
}

}  // namespace mkwvk::i18n
