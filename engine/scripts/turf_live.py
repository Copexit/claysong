#!/usr/bin/env python3
"""Read or change the actor turf prototype's settings through a running game's control bridge."""

import argparse
import os
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from time import monotonic

sys.path.insert(0, str(Path(__file__).resolve().parent))
from claysong_bridge import Bridge, Failed, check


SETTINGS = {
    "blades": "sim_turf_actor_blades",
    "reach": "sim_turf_actor_reach",
    "fade_start": "sim_turf_actor_fade_start",
}
PRESET_KEY = "sim_turf_actor_preset"
PRESET_NAMES = ("Off", "Low", "Default", "High", "Max")
RENDERER_KEY = "sim_turf_actor_renderer"
RENDERER_NAMES = ("Game's", "Claysong")


def tune(socket, changes, timeout=5, *, read_all=True, read_usage=False):
    bridge = Bridge(socket, timeout)
    try:
        result = {}
        renderer = changes.get("renderer")
        preset = changes.get("preset")
        changes_controls = preset is not None or any(changes.get(name) is not None for name in SETTINGS)
        if renderer == 0 and changes_controls:
            raise Failed("Select Claysong to change its turf preset or sliders")
        if renderer is not None:
            reply = check(bridge.request("option_set", name=RENDERER_KEY, value=renderer))
            result["renderer"] = reply["option"]["value"]
        elif read_all or changes:
            reply = bridge.request("option_get", name=RENDERER_KEY)
            if reply.get("error") != "not_found":  # Older prototype builds expose only the Claysong controls.
                result["renderer"] = check(reply)["option"]["value"]
        if result.get("renderer") == 0:
            if changes_controls:
                raise Failed("Select Claysong to change its turf preset or sliders")
        else:
            if preset is not None:
                check(bridge.request("option_set", name=PRESET_KEY, value=preset))
            for name, key in SETTINGS.items():
                if not (read_all or name in changes or preset is not None or renderer is not None):
                    continue
                value = changes.get(name)
                if value is None:
                    reply = check(bridge.request("option_get", name=key))
                else:
                    reply = check(bridge.request("option_set", name=key, value=value))
                result[name] = reply["option"]["value"]
            if result:
                result["preset"] = check(bridge.request("option_get", name=PRESET_KEY))["option"]["value"]
        usage = bridge.request("turf_stats", reply_timeout=timeout).get("turf") if read_usage else None
        return result, usage
    finally:
        bridge.close()


def control_window(socket):
    import tkinter as tk
    from tkinter import ttk

    window = tk.Tk()
    window.title("Claysong actor turf")
    page = ttk.Frame(window, padding=14)
    page.grid(sticky="nsew")
    window.columnconfigure(0, weight=1)
    page.columnconfigure(1, weight=1)
    fields = {}
    sliders = {}
    pending = {}
    updating = False
    status = tk.StringVar(value="Connecting")
    usage = tk.StringVar(value="Waiting for turf workload")

    def show_value(name, value):
        nonlocal updating
        updating = True
        if name == "renderer":
            display = RENDERER_NAMES[value]
        elif name == "preset":
            display = PRESET_NAMES[value] if 0 <= value < len(PRESET_NAMES) else "Custom"
        else:
            display = str(value)
        if fields[name].get() != display:
            fields[name].set(display)
        if name in sliders and sliders[name].get() != value:
            sliders[name].set(value)
        updating = False

    def entry_changed(name, low, high):
        nonlocal updating
        if updating:
            return
        try:
            value = int(fields[name].get())
        except ValueError:
            pending.pop(name, None)
            return
        if not low <= value <= high:
            pending.pop(name, None)
            return
        pending[name] = value
        updating = True
        sliders[name].set(value)
        updating = False

    def slider_changed(name):
        if updating:
            return
        value = sliders[name].get()
        pending[name] = value
        show_value(name, value)

    fields["renderer"] = tk.StringVar(value="Game's")
    ttk.Label(page, text="Turf renderer").grid(row=0, column=0, padx=(0, 14), pady=4, sticky="w")
    renderer_box = ttk.Combobox(page, values=RENDERER_NAMES, textvariable=fields["renderer"], state="readonly")
    renderer_box.grid(row=0, column=1, sticky="ew")
    ttk.Label(page, text="Renderer changes apply live").grid(row=1, column=0, columnspan=2, sticky="w")

    def renderer_changed(_event):
        if renderer_box.current() == 0:
            pending.clear()
        pending["renderer"] = renderer_box.current()

    renderer_box.bind("<<ComboboxSelected>>", renderer_changed)

    tuning = ttk.Frame(page)
    tuning.columnconfigure(1, weight=1)
    tuning.grid(row=2, column=0, columnspan=2, sticky="ew")
    tuning.grid_remove()
    fields["preset"] = tk.StringVar(value="Default")
    ttk.Label(tuning, text="Turf preset").grid(row=0, column=0, padx=(0, 14), pady=4, sticky="w")
    preset_box = ttk.Combobox(tuning, values=PRESET_NAMES, textvariable=fields["preset"], state="readonly")
    preset_box.grid(row=0, column=1, columnspan=2, sticky="ew")

    def preset_changed(_event):
        pending.pop("blades", None)
        if preset_box.get() != "Off":
            pending.pop("reach", None)
            pending.pop("fade_start", None)
        pending["preset"] = preset_box.current()

    preset_box.bind("<<ComboboxSelected>>", preset_changed)

    rows = (
        ("blades", "Density", 0, 150, 55),
        ("reach", "Reach in game units", 1, 100, 41),
        ("fade_start", "Fade start (% of Reach)", 0, 43, 0),
    )
    for index, (name, label, low, high, default) in enumerate(rows, 1):
        fields[name] = tk.StringVar(value=str(default))
        sliders[name] = tk.IntVar(value=default)
        ttk.Label(tuning, text=label).grid(row=index, column=0, padx=(0, 14), pady=4, sticky="w")
        scale = tk.Scale(tuning, from_=low, to=high, resolution=1, orient="horizontal", showvalue=False,
                         variable=sliders[name], length=230, highlightthickness=0)
        spinbox = ttk.Spinbox(tuning, from_=low, to=high, textvariable=fields[name], width=6)
        scale.grid(row=index, column=1, sticky="ew")
        spinbox.grid(row=index, column=2, padx=(8, 0))
        fields[name].trace_add("write", lambda *_args, key=name, lo=low, hi=high: entry_changed(key, lo, hi))
        sliders[name].trace_add("write", lambda *_args, key=name: slider_changed(key))

    read_requested = True
    future = None
    sent = {}
    before_request = {}
    retry_at = 0.0
    usage_due = 0.0

    def request_read():
        nonlocal read_requested, retry_at
        read_requested = True
        retry_at = 0.0

    def show_usage(counters):
        if not counters:
            usage.set("Waiting for turf workload")
            return
        lines = []
        demand = counters.get("blade_demand", 0)
        mesh_limit = counters["mesh_limit"]
        trigger_groups = counters.get("mesh_trigger_groups", 0)
        if trigger_groups:
            lines.append(f"Workgroup usage at activation   {100 * trigger_groups / mesh_limit:.2f}%   ({trigger_groups:,} / {mesh_limit:,})")
        for label, value, limit in (
            ("Blade buffer usage", "blades", "budget"),
            ("Blade compute workgroups", "compute", "compute_limit"),
            ("Auto-adjusted workgroup usage" if trigger_groups else "Current workgroup usage", "mesh", "mesh_limit"),
        ):
            used, maximum = counters[value], counters[limit]
            percent = 100 * used / maximum
            precision = 5 if 0 < percent < 0.01 else 2
            lines.append(f"{label}   {percent:.{precision}f}%   ({used:,} / {maximum:,})")
        if demand > counters["blades"]:
            lines.append(f"Blades requested   {demand:,}")
        if counters["mesh"] > mesh_limit:
            submitted = counters["mesh_submitted"]
            lines.append(f"Largest mesh pool submitted   {100 * submitted / mesh_limit:.2f}%   ({submitted:,} / {mesh_limit:,})")
        adjustment = counters.get("fade_power", 1) - 1
        lines.append(f"Auto GPU ceiling active   Adjustment level {adjustment}" if adjustment else "Auto GPU ceiling standing by")
        usage.set("\n".join(lines))

    def poll():
        nonlocal future, sent, before_request, read_requested, retry_at, usage_due
        if future is not None and future.done():
            try:
                values, counters = future.result()
            except (Failed, OSError, TimeoutError):
                status.set("Waiting for the test game")
                show_usage(None)
                retry_at = monotonic() + 1
                read_requested = True
                for name, value in sent.items():
                    if fields[name].get() == before_request[name]:
                        pending.setdefault(name, value)
            else:
                for name, value in values.items():
                    if name not in pending and fields[name].get() == before_request[name]:
                        show_value(name, value)
                if values.get("renderer") == 0:
                    tuning.grid_remove()
                elif "preset" in values:
                    tuning.grid()
                    if "renderer" not in values:
                        show_value("renderer", 1)
                show_usage(counters)
                status.set("Connected")
            future = None

        now = monotonic()
        if future is None and now >= retry_at and (read_requested or pending or now >= usage_due):
            sent = pending.copy()
            pending.clear()
            before_request = {name: field.get() for name, field in fields.items()}
            future = worker.submit(tune, socket, sent, timeout=1, read_all=read_requested, read_usage=True)
            read_requested = False
            usage_due = now + 0.25
        window.after(40, poll)

    actions_row = 3
    ttk.Button(page, text="Read current values", command=request_read).grid(row=actions_row, column=0, pady=8, sticky="w")
    ttk.Label(page, textvariable=status).grid(row=actions_row, column=1, columnspan=2, padx=8, sticky="w")
    ttk.Separator(page).grid(row=actions_row + 1, column=0, columnspan=3, sticky="ew", pady=(4, 8))
    ttk.Label(page, textvariable=usage, justify="left").grid(row=actions_row + 2, column=0, columnspan=3, sticky="w")
    with ThreadPoolExecutor(max_workers=1) as worker:
        window.after_idle(poll)
        window.mainloop()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--socket", default=os.environ.get("HOS_CONTROL", "claysong-actor-turf"))
    parser.add_argument("--gui", action="store_true", help="open the live settings window")
    parser.add_argument("--renderer", type=str.capitalize, choices=RENDERER_NAMES)
    parser.add_argument("--preset", type=str.capitalize, choices=PRESET_NAMES)
    for name in SETTINGS:
        parser.add_argument("--" + name.replace("_", "-"), type=int)
    args = parser.parse_args()
    if args.gui:
        control_window(args.socket)
        return
    try:
        changes = {name: getattr(args, name) for name in SETTINGS}
        if args.renderer is not None:
            changes["renderer"] = RENDERER_NAMES.index(args.renderer)
        if args.preset is not None:
            changes["preset"] = PRESET_NAMES.index(args.preset)
        values, _ = tune(args.socket, changes)
        if "renderer" in values:
            print(f"renderer {RENDERER_NAMES[values['renderer']]}")
        for name in SETTINGS:
            if name in values:
                print(f"{name} {values[name]}")
    except (Failed, OSError, TimeoutError) as exc:
        parser.exit(1, f"Turf control: {exc}\n")


if __name__ == "__main__":
    main()
