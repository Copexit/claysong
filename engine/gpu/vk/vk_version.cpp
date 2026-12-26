// Which Claysong this is (builder/crates/build-compile/src/generated/version.rs: the release and a fingerprint of the sources), for the Insert menu, the start-up
// screen and a bug report. builder/crates/build-compile gives CLAYSONG_VERSION to this file alone: the fingerprint changes with every
// source, and a new one then compiles this one small file, not vk_menu.cpp.
#ifndef CLAYSONG_VERSION
#define CLAYSONG_VERSION "unknown"
#endif

const char* mkwvk_version() { return CLAYSONG_VERSION; }
