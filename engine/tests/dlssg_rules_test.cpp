// (tests/test_dlssg_pace.py) gpu/vk/dlssg_rules.h: when NVIDIA Streamline is started for DLSS Frame Generation, the frames
// it is asked for, when a change of the Frame generation rows takes a restart, and when the Upscaler row alone keeps it
// out
#include "../gpu/vk/dlssg_rules.h"

#include <cstdio>
#include <cstdlib>

using namespace mkwvk::dlssg_rules;

#define CHECK(x) do { if (!(x)) { std::fprintf(stderr, "FAIL:%d %s\n", __LINE__, #x); std::exit(1); } } while (0)

// A build with Streamline, the rows asking DLSS FG for frames: Fixed 2x, by DLSS FG, the Upscaler DLSS (1)
static Start asking() {
    Start s;
    s.built = true;
    s.framegen = 2, s.framegen_by = 0, s.upscaler = 1;
    return s;
}

int main() {
    // ---- the start ----
    // (Streamline's log goes to a folder the sandboxed game writes, not to the game folder)
    CHECK(sl_logs_dir(L"C:\\Games\\Claysong", false) == L"C:\\Games\\Claysong\\logs");
    CHECK(sl_logs_dir(L"C:\\Games\\Claysong", true) == L"C:\\Games\\Claysong\\diagnostics\\logs");

    // (a layer's manifest the builder wrote is used only when it names this renderer, once)
    const std::string mine = "C:\\\\G\\\\longshot_vk.dll";
    CHECK(layer_manifest_names("{ \"library_path\": \"" + mine + "\" }", mine));
    CHECK(!layer_manifest_names("{ \"library_path\": \"C:\\\\G\\\\evil.dll\" }", mine));
    CHECK(!layer_manifest_names("{ \"library_path\": \"" + mine + ".evil.dll\" }", mine));
    CHECK(!layer_manifest_names("{ \"library_path\": \"" + mine + "\", \"library_path\": \"C:\\\\evil.dll\" }", mine));
    CHECK(!layer_manifest_names("", mine) && !layer_manifest_names("{ \"library_path\": \"\" }", ""));

    CHECK(!starts(Start{}));   // (nothing set: a build without Streamline, the rows' defaults)
    CHECK(starts(asking()));
    {
        Start s = asking();
        s.built = false;   // (a build without Streamline's SDK: never)
        CHECK(!possible(s) && !starts(s));
    }
    // (the run's switches that leave no DLSS FG to make: RX_VK_DLSSG=0, --prepare-shaders, RX_VK_DLSS=0 or RX_VK_DLSS_FG=0,
    // RX_VK_FRAMEGEN=0)
    for (int i = 0; i < 4; i++) {
        Start s = asking();
        (i == 0 ? s.killed : i == 1 ? s.prepare_only : i == 2 ? s.dlss_fg_off : s.framegen_off) = true;
        CHECK(!possible(s) && !starts(s) && asked(s));
    }
    // (the Frame generation row: Off and Auto never, each fixed multiplier does)
    for (int fg = 0; fg <= 8; fg++) {
        Start s = asking();
        s.framegen = fg;
        CHECK(starts(s) == (fg >= 2));
    }
    // (the Frame generation by row: DLSS FG alone, unless RX_VK_DLSS_FG=1 forces it)
    for (int by = 0; by <= 2; by++) {
        Start s = asking();
        s.framegen_by = by;
        CHECK(starts(s) == (by == 0));
        s.dlss_fg_forced = true;
        CHECK(starts(s));
    }
    // (the Upscaler row: DLSS (1) and DLAA (2) alone. With FSR 3.1, FSR 4 or XeSS, NGX's DLSS-G or the renderer's own frame
    // generation makes the frames, as without Streamline: started with FSR 4, which does not run on an NVIDIA GPU, Streamline
    // gave up, and its DLSS-G plugin still presented every frame through a swapchain of its own for the whole run)
    for (int up = 0; up <= 8; up++) {
        Start s = asking();
        s.upscaler = up;
        const bool dlss = up == 1 || up == 2;
        CHECK(temporal(s) == (up != 0 && up != 6));   // (what DLSS-G is asked for while it runs, frames())
        CHECK(starts(s) == dlss);
        CHECK(restart_needed(NOT_STARTED, true, s) == dlss);   // (offered only where it would start)
        CHECK(restart_needed(RUNNING, true, s) == !dlss);      // (the Upscaler changed while it runs: off at the restart)
        // (changed in the game while Streamline's loader is the renderer's: another than DLSS or DLAA waits for the restart,
        // DLSS going on until then, vk_dlssg.h dlssg_upscaler)
        CHECK(upscaler_waits(asking(), up) == !dlss);
        // (a switch that chooses the run's Upscaler goes over the row: RX_VK_DLSS=1 or 2 starts it, RX_VK_FSR=1, RX_VK_FSR4 or
        // RX_VK_XESS does not. Started by RX_VK_DLSS, the row's value runs only where no switch goes over it: nothing waits)
        for (int sw = 0; sw <= 8; sw++) {
            s.upscaler_switch = sw;
            CHECK(starts(s) == (sw == 1 || sw == 2));
            if (sw == 1 || sw == 2) CHECK(!upscaler_waits(s, (up + 3) % 9));
        }
    }

    // ---- the made frames a set ----
    {
        Start s = asking();
        CHECK(frames(s, 1) == 1);   // (2x on an RTX 40)
        s.framegen = 4;
        CHECK(frames(s, 1) == 1);   // (4x asked where DLSS FG makes one: 2x)
        CHECK(frames(s, 3) == 3);   // (an RTX 50: 4x)
        s.framegen = 3;
        CHECK(frames(s, 3) == 2);
        s.framegen = 8;
        CHECK(frames(s, 3) == 3);
        CHECK(frames(s, 0) == 0);   // (not known yet: none)
        s.framegen = 1;
        CHECK(frames(s, 3) == 0);   // (Auto: not DLSS FG's)
        s.framegen = 0;
        CHECK(frames(s, 3) == 0);
        s = asking();
        s.framegen_by = 1;
        CHECK(frames(s, 3) == 0);   // (the rows changed to another maker while it runs: no frames)
        s = asking();
        s.upscaler = 6;
        CHECK(frames(s, 3) == 0);   // (the Upscaler turned off while it runs: nothing to make them from)
    }

    // ---- the restart ----
    // not started (NGX's DLSS FG, or the renderer's own frame generation): asked for when the rows would start Streamline,
    // and it could start
    CHECK(restart_needed(NOT_STARTED, true, asking()));
    CHECK(!restart_needed(NOT_STARTED, false, asking()));   // (its files are not there, or DLSS FG does not run on this GPU)
    {
        Start s = asking();
        s.framegen = 0;
        CHECK(!restart_needed(NOT_STARTED, true, s));
        s.framegen = 1;
        CHECK(!restart_needed(NOT_STARTED, true, s));
        s = asking();
        s.framegen_by = 2;
        CHECK(!restart_needed(NOT_STARTED, true, s));
        s = asking();
        s.killed = true;
        CHECK(!restart_needed(NOT_STARTED, true, s));   // (RX_VK_DLSSG=0: NGX makes them, in this run and the next)
    }
    // running: asked for when another is to make the frames; Frame generation Off needs none, and neither does another
    // multiplier
    CHECK(!restart_needed(RUNNING, true, asking()));
    {
        Start s = asking();
        s.framegen = 4;
        CHECK(!restart_needed(RUNNING, true, s));
        s.framegen = 0;
        CHECK(!restart_needed(RUNNING, true, s));
        s.framegen = 1;
        CHECK(restart_needed(RUNNING, true, s));   // (Auto: the renderer's own)
        s = asking();
        s.framegen_by = 1;
        CHECK(restart_needed(RUNNING, true, s));
        s = asking();
        s.upscaler = 6;
        CHECK(restart_needed(RUNNING, true, s));   // (no temporal Upscaler: the renderer's own frame generation makes them)
        s.framegen = 0;
        CHECK(!restart_needed(RUNNING, true, s));
    }
    // (running, a restart asked for: the rows that take it ask DLSS FG for no frames, so none are made until the restart,
    // the renderer's own frame generation being off for the run; the Frame generation by row's line says so. The Upscaler
    // as rows_now reads it while it runs: DLSS or DLAA, another one waiting for the restart, vk_dlssg.cpp dlssg_upscaler)
    for (int up : kStreamlineUpscalers)
        for (int fg = 0; fg <= 8; fg++)
            for (int by = 0; by <= 2; by++)
                for (int forced = 0; forced <= 1; forced++) {
                    Start s = asking();
                    s.upscaler = up, s.framegen = fg, s.framegen_by = by, s.dlss_fg_forced = forced == 1;
                    if (restart_needed(RUNNING, true, s)) CHECK(frames(s, 3) == 0);
                }
    // it gave up on this GPU: the renderer runs as without it, whatever the rows say
    for (int fg = 0; fg <= 8; fg++)
        for (int by = 0; by <= 2; by++) {
            Start s = asking();
            s.framegen = fg, s.framegen_by = by;
            CHECK(!restart_needed(GAVE_UP, true, s));
        }

    // ---- the Upscaler that keeps it out ----
    // not started, it could start, the rows ask DLSS FG for frames: with another Upscaler than DLSS or DLAA on the row, NGX's
    // DLSS-G makes them, without Streamline (the Frame generation by row's line says so, and that DLSS or DLAA brings it)
    for (int up = 0; up <= 8; up++) {
        Start s = asking();
        s.upscaler = up;
        const bool other = up != 1 && up != 2 && up != 0 && up != 6;   // (FSR 3.1, FSR 4, XeSS and their Native AA)
        CHECK(upscaler_keeps_out(NOT_STARTED, true, s) == other);
        CHECK(!upscaler_keeps_out(NOT_STARTED, false, s));   // (its files are not there, or DLSS FG does not run on this GPU)
        CHECK(!upscaler_keeps_out(RUNNING, true, s));        // (it makes the frames: the Upscaler row's change waits)
        CHECK(!upscaler_keeps_out(GAVE_UP, true, s));        // (it gave up on this GPU: no Upscaler brings it back)
        // (a switch that chooses the run's Upscaler goes over the row: choosing DLSS or DLAA on the row would change nothing)
        for (int sw = 0; sw <= 8; sw++) {
            Start w = s;
            w.upscaler_switch = sw;
            CHECK(!upscaler_keeps_out(NOT_STARTED, true, w));
        }
    }
    {
        Start s = asking();
        s.upscaler = 3;   // (FSR 3.1)
        CHECK(upscaler_keeps_out(NOT_STARTED, true, s));
        s.built = false;   // (a build without Streamline's SDK: nothing to bring in)
        CHECK(!upscaler_keeps_out(NOT_STARTED, true, s));
        for (int i = 0; i < 4; i++) {   // (RX_VK_DLSSG=0, --prepare-shaders, RX_VK_DLSS=0 or RX_VK_DLSS_FG=0, RX_VK_FRAMEGEN=0)
            Start k = asking();
            k.upscaler = 3;
            (i == 0 ? k.killed : i == 1 ? k.prepare_only : i == 2 ? k.dlss_fg_off : k.framegen_off) = true;
            CHECK(!upscaler_keeps_out(NOT_STARTED, true, k));
        }
        for (int fg = 0; fg <= 8; fg++) {   // (Off and Auto: DLSS FG makes none; each fixed multiplier)
            Start f = asking();
            f.upscaler = 3, f.framegen = fg;
            CHECK(upscaler_keeps_out(NOT_STARTED, true, f) == (fg >= 2));
        }
        for (int by = 0; by <= 2; by++) {   // (DLSS FG alone, unless RX_VK_DLSS_FG=1 forces it)
            Start b = asking();
            b.upscaler = 3, b.framegen_by = by;
            CHECK(upscaler_keeps_out(NOT_STARTED, true, b) == (by == 0));
            b.dlss_fg_forced = true;
            CHECK(upscaler_keeps_out(NOT_STARTED, true, b));
        }
    }

    // ---- the DLSS FG through row: Streamline or NGX ----
    // (at NGX Streamline does not start, where it would at Streamline; the rows still ask DLSS FG for its frames, so a change
    // while it runs leaves it making them until the restart. The row alone keeps it out: said in the log)
    {
        Start s = asking();
        CHECK(s.through == kThroughStreamline && starts(s) && !through_keeps_out(s));
        s.through = kThroughNgx;
        CHECK(!starts(s) && asked(s) && possible(s) && frames(s, 1) == 1);
        CHECK(through_keeps_out(s));
        s.framegen = 1;   // (Auto: Streamline would not start either way)
        CHECK(!starts(s) && !through_keeps_out(s));
        s = asking();
        s.through = kThroughNgx, s.killed = true;   // (RX_VK_DLSSG=0 keeps it out, not the row)
        CHECK(!starts(s) && !through_keeps_out(s));
        s = asking();
        s.through = kThroughNgx, s.upscaler = 3;   // (FSR 3.1 keeps it out, not the row; and not the Upscaler's line's either)
        CHECK(!through_keeps_out(s) && !upscaler_keeps_out(NOT_STARTED, true, s));
    }
    // (the restart: who names it. Exactly the restart restart_needed asks for, one row at a time: the DLSS FG through row
    // where it alone takes it (with it as the run started there is none), the Frame generation by row otherwise)
    for (int run = NOT_STARTED; run <= GAVE_UP; run++)
        for (int could = 0; could <= 1; could++)
            for (int start_through = 0; start_through <= 1; start_through++)
                for (int through = 0; through <= 1; through++)
                    for (int fg = 0; fg <= 8; fg++)
                        for (int by = 0; by <= 2; by++)
                            for (int up = 0; up <= 8; up++) {
                                Start s = asking();
                                s.through = through, s.framegen = fg, s.framegen_by = by, s.upscaler = up;
                                const bool needed = restart_needed((Run)run, could == 1, s);
                                const bool own = through_restart((Run)run, could == 1, s, start_through);
                                CHECK(!own || needed);
                                if (through == start_through) CHECK(!own);   // (the row as it started: never its)
                            }
    {
        // (Streamline runs; the row to NGX: its restart, Streamline making the frames until then)
        Start s = asking();
        s.through = kThroughNgx;
        CHECK(restart_needed(RUNNING, true, s) && through_restart(RUNNING, true, s, kThroughStreamline));
        CHECK(frames(s, 1) == 1);
        // (and Frame generation by to Built-in FG too: the Frame generation by row's, it would take one with the row back)
        s.framegen_by = 1;
        CHECK(restart_needed(RUNNING, true, s) && !through_restart(RUNNING, true, s, kThroughStreamline));
        // (and Frame generation Off: none, nothing is made either way)
        s = asking();
        s.through = kThroughNgx, s.framegen = 0;
        CHECK(!restart_needed(RUNNING, true, s) && !through_restart(RUNNING, true, s, kThroughStreamline));
        // (NGX started the run; the row to Streamline where it could start: its restart; where it could not, none)
        s = asking();
        CHECK(through_restart(NOT_STARTED, true, s, kThroughNgx));
        CHECK(!through_restart(NOT_STARTED, false, s, kThroughNgx));
        // (NGX because of Frame generation by FSR 3.1 FG at the start, the row at Streamline: DLSS FG back is the Frame
        // generation by row's restart)
        CHECK(!through_restart(NOT_STARTED, true, s, kThroughStreamline) && restart_needed(NOT_STARTED, true, s));
        // (it gave up on this GPU: no restart, whatever the row)
        s.through = kThroughNgx;
        CHECK(!through_restart(GAVE_UP, true, s, kThroughStreamline));
    }
    // (what the row shows: hidden without both makers here, at Frame generation Off, by another than DLSS FG, without a
    // temporal Upscaler or with a switch that leaves no DLSS FG; locked at RX_VK_DLSSG=0, Auto and another Upscaler)
    {
        CHECK(through_row(true, asking()) == THROUGH_CHOICE);
        CHECK(through_row(false, asking()) == THROUGH_HIDDEN);
        for (int fg = 0; fg <= 8; fg++) {
            Start s = asking();
            s.framegen = fg;
            CHECK(through_row(true, s) == (fg == 0 ? THROUGH_HIDDEN : fg == 1 ? THROUGH_AUTO : THROUGH_CHOICE));
        }
        for (int by = 0; by <= 2; by++) {
            Start s = asking();
            s.framegen_by = by;
            CHECK(through_row(true, s) == (by == 0 ? THROUGH_CHOICE : THROUGH_HIDDEN));
            s.dlss_fg_forced = true;   // (RX_VK_DLSS_FG=1: DLSS FG whatever the row)
            CHECK(through_row(true, s) == THROUGH_CHOICE);
        }
        for (int up = 0; up <= 8; up++) {
            Start s = asking();
            s.upscaler = up;
            CHECK(through_row(true, s) == (up == 0 || up == 6 ? THROUGH_HIDDEN : up == 1 || up == 2 ? THROUGH_CHOICE
                                                                                                    : THROUGH_UPSCALER));
        }
        Start s = asking();
        s.killed = true;
        CHECK(through_row(true, s) == THROUGH_SWITCH);
        s.framegen = 1;   // (the switch first: it holds the row whatever else)
        CHECK(through_row(true, s) == THROUGH_SWITCH);
        for (int i = 1; i < 4; i++) {   // (--prepare-shaders, RX_VK_DLSS=0 or RX_VK_DLSS_FG=0, RX_VK_FRAMEGEN=0: nothing to run)
            Start k = asking();
            (i == 1 ? k.prepare_only : i == 2 ? k.dlss_fg_off : k.framegen_off) = true;
            CHECK(through_row(true, k) == THROUGH_HIDDEN);
        }
        s = asking();
        s.built = false;
        CHECK(through_row(true, s) == THROUGH_HIDDEN);
    }

    // (a saved NGX needs NGX's DLSS-G runtime: without it, Streamline. The restarts' could, and the row's two makers: a
    // run started at NGX keeps the row where NGX's own DLSS-G said no, so the player can choose Streamline again)
    {
        CHECK(through_saved(kThroughNgx, true) == kThroughNgx);
        CHECK(through_saved(kThroughNgx, false) == kThroughStreamline);
        CHECK(through_saved(kThroughStreamline, true) == kThroughStreamline);
        CHECK(through_saved(kThroughStreamline, false) == kThroughStreamline);
        for (int files = 0; files <= 1; files++)
            for (int fg = 0; fg <= 1; fg++)
                for (int dlss = 0; dlss <= 1; dlss++)
                    for (int ngx = 0; ngx <= 1; ngx++)
                        for (int start = 0; start <= 1; start++) {
                            const bool could = through_could(files, fg, dlss, start);
                            const bool offered = through_offered(files, fg, dlss, ngx, start);
                            CHECK(could == (files && (fg || (start == kThroughNgx && dlss))));
                            if (start == kThroughStreamline) CHECK(offered == (files && fg && ngx));
                            else CHECK(offered == could);
                            if (!files) CHECK(!could && !offered);   // (never without Streamline's files passing)
                        }
        // (started at NGX, NGX's DLSS-G refused here, DLSS runs: the row shows and its Streamline takes a restart)
        Start s = asking();
        CHECK(through_offered(true, false, true, true, kThroughNgx) && through_could(true, false, true, kThroughNgx));
        CHECK(through_restart(NOT_STARTED, through_could(true, false, true, kThroughNgx), s, kThroughNgx));
        // (started at Streamline, NGX's DLSS-G runtime missing: no NGX to offer)
        CHECK(!through_offered(true, true, true, false, kThroughStreamline));
    }

    std::puts("PASS: Streamline starts where the saved rows ask DLSS FG for frames, and a change of them that needs it, or no "
              "longer does, takes a restart; another Upscaler than DLSS or DLAA keeps it out, the row's to change; the DLSS "
              "FG through row at NGX keeps it out, and names the restart it alone takes");
    return 0;
}
