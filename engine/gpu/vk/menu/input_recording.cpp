// The Insert menu's input recordings (issue 1113, host/input_movie.c), the Debug tab's Input recording section after the
// Developer one (the tab draws its rows itself: vk_menu.cpp debug_rows, the tools' group, the Developer's, then this): Record
// input starts a recording of everything the player's input does to the game (the controller, the gyroscope, the mouse
// camera, the Debug tools' actions and rows) from Hero's next update, and stops it; Play recording opens the Play recording
// page: Stop while one plays, the last recording, then the recordings folder's, newest first (an empty state, which records,
// when there is none). A recording plays from where it started: Hero is taken to its age and map first (the Debug tab's age switch and
// teleport) and put at its start, with Drift correction's choice (HOS_INPUT_SYNC's, the switch's for a playback from the
// switches). Recordings go to the player's folder, recordings/. The rows work with the Debug tools on or off.
#include "menu_module.h"

#include <functional>
#include <string>

#include "menu/settings_apply.h"   // (#2434: MENU_PRESS)

namespace mkwvk {

namespace {


int pressed = -2;   // (the recording row pressed last: -1 Last recording, else its index; -2 none)
bool playing() { return menu_input_status().mode == 2; }
/// A recording row pressed: played, or while one plays, that one stopped (whichever row the selection is on)
void play_or_stop(int index) {
    if (playing()) {
        menu_input_play(0);
        return;
    }
    pressed = index;
    if (index < 0) menu_input_play(1);
    else menu_input_play_file(index);
}
void record_press() { menu_input_record(menu_input_status().mode != 1); }

} // namespace


// (#2434: its buttons by their keys, apart from the rows: the game's typed press)
MENU_PRESS(record_input, "record_input", false) { record_press(); }
MENU_PRESS(stop_playback, "stop_playback", false) { menu_input_play(0); }
MENU_PRESS(last_recording, "last_recording", false) { play_or_stop(-1); }
MENU_PRESS(no_recordings, "no_recordings", false) { menu_input_record(menu_input_status().mode != 1); }

} // namespace mkwvk
