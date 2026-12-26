// The Insert menu's Bug report (vk_menu.cpp, the Gameplay tab): one press asks the builder to write what an issue needs
// into a folder of its own, bug-reports/<date>_<time> in the game folder, and to open it (the channel's bug_report op:
// build_driver::bug_report). The game sends only what it alone knows: its version, the GPU and its driver, the settings not
// at their defaults, and a picture of the game's frame without the menu (vk_replay.cpp's shot_ask takes it at its next
// present, into the game's own temp folder, and it goes to the builder as a file of the game's, never a path). The builder
// adds this PC, where the player is, the switches and both logs, the home folder and the user's name out of them. Nothing
// is sent anywhere: the player attaches the files to an issue. Apart from Vulkan and the menu, for tests/test_bug_report.py.
// And this PC's CPU and system, as the renderer's report lines and the performance summaries say them.
#pragma once

#include <cstddef>
#include <cstdint>
#include <string>

namespace mkwvk::bug_report {

/// What a report is made of: the menu's part
struct Inputs {
    std::string version;   // CLAYSONG_VERSION, as the log's first line has it
    std::string gpu;       // the device the game runs on and its driver, as the form asks: "NVIDIA GeForce RTX 4090, NVIDIA 580.95.05"
    std::string options;   // the game's settings not at their defaults, a "Name: value (default: value)" line each
    int picture_wait_ms = 3000;   // how long the report waits for its picture before it goes without one
    void (*log)(const char* line) = nullptr;
    /// Asks the renderer for a PNG of its next frame without the menu at path, answered by picture_written(ticket, ...) once it
    /// is written (vk_menu.cpp: vk_replay.cpp's shot_ask). False, or none: the report goes without a picture
    bool (*ask_picture)(const char* path, uint64_t ticket) = nullptr;
    /// The builder's bug_report (MkwVkHost.builder_bug_report): 1 written, the folder in dir; 0 not, why in dir; -1 no builder
    int (*send)(const char* version, const char* gpu, const char* options, const void* picture, size_t size, char* dir,
                size_t cap) = nullptr;
};

/// The processor's own name (cpuid's brand string: "AMD Ryzen 5 5600X 6-Core Processor"), "" when it has none (not x86)
std::string cpu_name();
/// CPU (and its threads), RAM and system: "13th Gen Intel(R) Core(TM) i9-13900K (32 threads), 94 GB, Arch Linux (Linux 7.2.15)"
std::string system_text();
/// Its two halves, for the crash report's report: lines (docs/dev/reference/crash-window.md): the CPU, its threads and the RAM
/// ("13th Gen Intel(R) Core(TM) i9-13900K (32 threads), 94 GB"), and the system ("Arch Linux (Linux 7.2.15)")
std::string cpu_text();
std::string os_text();

/// Asks for the picture (ask_picture), waits for it (picture_wait_ms) and sends the report (send): its folder relative to the
/// game folder ("bug-reports/2026-11-10_22-41-05"), or "" when it was not written
std::string write(const Inputs& in);
/// write() on a thread of its own: false while one is still being written
bool start(Inputs in);
enum State { kIdle, kSaving, kSaved, kFailed };
State state();
/// The last report's folder relative to the game folder (kSaved), or why it was not written (kFailed)
std::string shown();

/// (the renderer: ask_picture's answer) The picture was written, or could not be. One that comes after the report went without
/// it (picture_wait_ms) is removed again, as the report says it has none
void picture_written(uint64_t ticket, bool ok);

}  // namespace mkwvk::bug_report
