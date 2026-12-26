// The Insert menu's languages (vk_menu_i18n.cpp): the Menu language row's list, the game's language, and the language's code
// the menu system mod looks its translations up in (game/mods/menu/strings/, claysong/i18n). The renderer's own texts are
// English.
#pragma once

#include <string>
#include <utility>
#include <vector>

namespace mkwvk::i18n {

/// The language now: an index into the menu's languages (0 English)
int lang_now();
/// Its code ("pt-BR", "ja", "en")
const char* lang_code();
/// The Menu language row's choices: 0 Auto, then each of the menu's languages by its own name
int lang_count();
const char* lang_name(int index);
/// The language the game runs in, e.g. "pt-BR", read once as host/nn_applet.c reads it: HOS_LANGUAGE, else the settings'
/// game_language (the player's choice, or the build's language), else a language.txt a build from before left (its first line
/// that is not blank or a comment and names a language the game has), any case, "en-US" when none does. The menu's Auto
/// follows it until the next start
const std::string& game_language();
/// The host's answer to that (MkwVkHost.game_language, set at the renderer's start; null: the rule above, read here)
extern const char* (*played_language)();

/// The game's languages, as longshot-builder LANGUAGES lists them (game_language='s codes), each by its own name
int game_lang_count();
const char* game_lang_code(int index);
const char* game_lang_name(int index);
/// The index of the game's language at its next start (the settings', else a leftover language.txt's; the one it runs in until a
/// change), 0 (English (US)) when it is none of them
int game_lang_index();
/// The player's choice of language set to that one: the game's setting game_language (menu/language.cpp), which the game
/// keeps as the settings' game_language=<code> and the host reads at its next start, so an update or a rebuild keeps it.
/// False for an index that is not a language. The menu's Auto stays on game_language() until the restart
bool set_game_language(int index);
/// The languages' names the Game language and Menu language rows showed (game_lang_name, lang_name) since the last call, as
/// {code, name}: those with letters past Latin (Русский, 日本語, 한국어, 简体中文 ...), each once. vk_paint.cpp merges in a font
/// of their letters when the menu's fonts lack them, whatever language the menu is in
std::vector<std::pair<std::string, std::string>> names_shown_since();

/// What the renderer draws itself in the menu's language (the start-up screen, the FPS counter, the frame's prompts): the
/// engine's own strings, game/strings/<lang>.json, through MkwVkHost.engine_text (defined in vk_menu.cpp); the English
/// itself with no host or no such text. The string stays valid for the run
const char* engine(const char* english);

}  // namespace mkwvk::i18n
