/* (claysong) The headset's choices as plain functions (gpu/vk/vk_headset.cpp, vk_headset_picture.cpp): where the screen stands,
   which copy of the game's picture is written and shown, what a session state asks for. No Vulkan and no OpenXR:
   tests/test_headset_rules.py compiles them as they are. Metres, right-handed, x right, y up, -z ahead, as OpenXR's spaces. */
#pragma once

#include <cmath>
#include <cstdint>
#include <string>
#include <vector>

namespace mkwvk::headset_rules {

struct Vec3 {
    float x = 0, y = 0, z = 0;
};
struct Quat {
    float x = 0, y = 0, z = 0, w = 1;
};
struct Pose {
    Quat turn;
    Vec3 place;
};

/// q's turn of v
inline Vec3 rotate(const Quat& q, const Vec3& v) {
    const Vec3 t{2 * (q.y * v.z - q.z * v.y), 2 * (q.z * v.x - q.x * v.z), 2 * (q.x * v.y - q.y * v.x)};
    return {v.x + q.w * t.x + q.y * t.z - q.z * t.y, v.y + q.w * t.y + q.z * t.x - q.x * t.z,
            v.z + q.w * t.z + q.x * t.y - q.y * t.x};
}

/// Whether an eye's view is turned from the head's (a canted display): more than about a degree
inline bool eye_turned(const Quat& eye) { return std::fabs(eye.w) < 0.99996f; }

// ---- the screen ----

constexpr float kScreenMetres = 3.5f;             // how far ahead of the head it stands
constexpr float kScreenHalfWidth = 0.70020754f;   // tan 35 degrees: it is 70 degrees wide from there

/// The screen set in front of a head: level and upright, at the head's height, whatever its pitch and roll (looking straight
/// up or down: the way the top or the bottom of the head then points)
inline Pose screen_place(const Pose& head) {
    Vec3 ahead = rotate(head.turn, {0, 0, -1});
    float flat = std::hypot(ahead.x, ahead.z);
    if (flat < 0.05f) {
        const Vec3 top = rotate(head.turn, {0, ahead.y > 0 ? -1.0f : 1.0f, 0});
        ahead = top, flat = std::hypot(top.x, top.z);
    }
    ahead = {ahead.x / flat, 0, ahead.z / flat};
    const float yaw = std::atan2(-ahead.x, -ahead.z);
    return {{0, std::sin(yaw / 2), 0, std::cos(yaw / 2)},
            {head.place.x + ahead.x * kScreenMetres, head.place.y, head.place.z + ahead.z * kScreenMetres}};
}

struct Size {
    float w = 0, h = 0;
};
/// The screen's size for a picture of w x h square pixels
inline Size screen_size(uint32_t w, uint32_t h) {
    const float width = 2 * kScreenMetres * kScreenHalfWidth;
    return {width, width * (float)h / (float)w};
}

// ---- the copies of the game's picture: each is done at a value of the replay's timeline (0: none in it) ----

/// The newest one the GPU has done (done: the timeline now); -1 none
inline int newest_slot(const uint64_t* values, int n, uint64_t done) {
    int k = -1;
    for (int i = 0; i < n; i++)
        if (values[i] && values[i] <= done && (k < 0 || values[i] > values[k])) k = i;
    return k;
}
/// The one the next picture goes into: empty or done, and neither being read (reading, -1 none) nor the newest done, so the
/// headset always has one to show. The lowest, so no more are made than are used; -1 none (that picture is left out)
inline int free_slot(const uint64_t* values, int n, uint64_t done, int reading) {
    const int newest = newest_slot(values, n, done);
    for (int i = 0; i < n; i++)
        if (i != reading && i != newest && values[i] <= done) return i;
    return -1;
}

// ---- the session ----

enum class Act { None, Begin, End, Quit };
/// What a session state (XrSessionState's number) asks for. Quit: the headset is over for this run
inline Act session_act(int state) {
    switch (state) {
    case 2: return Act::Begin;   // READY
    case 6: return Act::End;     // STOPPING
    case 7:                      // LOSS_PENDING
    case 8: return Act::Quit;    // EXITING
    default: return Act::None;
    }
}
/// Whether the screen is set in front of the head again: the headset was taken off and put on (SYNCHRONIZED comes on the way)
inline bool session_places(int state) { return state == 3; }

/// The first of want that have has, in want's order; none when it has none of them
template <class T>
inline T pick(const std::vector<T>& want, const std::vector<T>& have, T none) {
    for (const T& w : want)
        for (const T& h : have)
            if (w == h) return w;
    return none;
}

/// The runtime's list of Vulkan extensions: names with a space between them, a 0 at the end
inline std::vector<std::string> words(const std::string& list) {
    std::vector<std::string> out;
    for (size_t at = 0; at < list.size();) {
        size_t end = at;
        while (end < list.size() && list[end] != ' ' && list[end]) end++;
        if (end > at) out.push_back(list.substr(at, end - at));
        at = end + 1;
    }
    return out;
}

}  // namespace mkwvk::headset_rules
