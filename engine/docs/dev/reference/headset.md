# Headset

The **Headset** row shows the game in an OpenXR headset: on a screen set in the room, at the headset's own rate, whatever
the game's. The code is `gpu/vk/vk_headset.cpp` (the runtime, the session and its thread), `gpu/vk/vk_headset_picture.cpp`
(the game's picture, copied on the thread that presents) and `gpu/vk/headset_rules.h` (the decisions, checked without a
game by `tests/test_headset_rules.py`). `gpu/vk/vk_headset.h` is all the rest of the renderer calls.

## Off

With the row off the options file's `headset=` line is read once and nothing else is done: no OpenXR library is opened, no
extension is asked for, no thread is started, and every call is one test. The row is read at the start, before the Vulkan
instance is made, so a change takes a restart. A run with no window starts the headset too: turn the row off for timing.

## The start

1. Before the instance: the OpenXR loader (`openxr_loader.dll` in the executable's folder or the game folder,
   `libopenxr_loader.so.1` of the system: [the player's](../../user/advanced.md#headset), never shipped) is opened by name,
   then the active runtime, then its headset. The instance extensions it asks for are added.
2. Before the device: the GPU it drives must be the game's, and the device has every extension it asks for. With more than
   one GPU the player chooses the headset's in **GPU device**: the game does not move to it by itself.
3. `start`: the session on the replay's own device and queue, then the thread.

A step that fails turns the headset off for the run, with one warn line that names it (`vk: headset: ...: off this run`).
On Linux, with the row on, the [sandbox](sandbox.md#a-headset) gives the active runtime's manifest, its library's folder
and, for Monado and WiVRn, its socket; another runtime spoken to through a socket or shared memory (SteamVR: not run
confined) may not be reached with it on, and then looks like no runtime. With the sandbox on, quit and start the game
after turning the row on: a restart from the Insert menu keeps the sandbox's rules of the run before. On Windows the
sandbox gives a headset nothing yet: `HOS_SANDBOX=0`.

## The picture

`do_present` hands over the picture the game presents, before the window's own passes. It is copied into one of six images
with one blit in the frame's recording, at most as wide as an eye's recommended size, in square pixels. The headset's
thread takes the newest one the replay's timeline says is done, so it never waits for the game, and the game never waits
for it: with no image free, that frame's picture is left out.

What is drawn at the window is not in it: the Insert menu, mod overlays, Sharpness, the Window scaling filter and the mods'
output effects (Colour vision, the CRT filter: they run in the window's scaling pass, at its size; one warn line says so). With
the headset on there is no HDR surface (`hdr_sdr_headset`), no frame generation, and V-Sync Auto is Off.

## The thread

It ends a frame each time the runtime asks for one, with one quad layer: the screen, 70 degrees wide from 3.5 m, level, set
in front of the head when the first frame is shown, after the headset was taken off, and after a recenter. The quad's
swapchain is written only when there is a newer picture; a runtime shows the image released last. Before the first picture
the screen is black, so a frame always has a layer.

The runtime may use the session's queue inside the calls XR_KHR_vulkan_enable names, so each is made through `held()`, under
`dev.present_mu` as the replay's own submits are, one call at a time and never across a wait (`xrWaitFrame`,
`xrWaitSwapchainImage`, the fence). The thread records into a command buffer of its own, outside the recorder
(`tests/test_recorder_sync.py`).

| Case | What happens |
|---|---|
| The headset taken off, the runtime pausing (STOPPING) | The session ends, the game goes on in its window; it begins again when the runtime is ready |
| The session or the runtime lost, or the player quits it there | The headset is over for this run (one warn line); the game goes on in its window |
| A call of the thread fails | The same, the line names the call |
| The game closes | The session is asked to stop, the thread joined; 2 s at most. A close while the start makes the session lets it go, and no thread starts after a close. A copy the GPU has not finished by then is left with the session, its swapchain and the copy's pool for the process's exit, never destroyed under it (`tests/test_headset_lifetime.py`) |
| The GPU lost | As without a headset |
