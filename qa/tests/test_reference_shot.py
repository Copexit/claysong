#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Unit tests for check_reference_shot.py (pure Python stdlib)."""

from __future__ import annotations

import json
import os
import struct
import subprocess
import sys
import tempfile
import unittest
import zlib
from pathlib import Path
from typing import Callable, List, Optional, Tuple

QA_DIR = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(QA_DIR))

import check_reference_shot as crs  # noqa: E402

# Local reference PNGs (not in the repo): set CLAYSONG_REFERENCE_DIR to run the real-screenshot tests.
REF_DIR = Path(os.environ.get("CLAYSONG_REFERENCE_DIR") or "/nonexistent-claysong-reference")


def _find_ref(pattern: str) -> Path:
    matches = sorted(REF_DIR.glob(pattern))
    return matches[0] if matches else REF_DIR / pattern


REF_DAY_HOT = _find_ref("*-spawn-day-hot.png")
REF_DAY_WARM = _find_ref("*-spawn-day-warm-*.png")
REF_NIGHT = _find_ref("*-spawn-night-cooled.png")
REF_WHITE_WORLD = _find_ref("*-first-visit-shaders-compiling.png")


def _png_chunk(chunk_type: bytes, data: bytes) -> bytes:
    crc = zlib.crc32(chunk_type + data) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + chunk_type + data + struct.pack(">I", crc)


def write_synthetic_png(
    path: Path,
    width: int,
    height: int,
    pixel_fn: Callable[[int, int], Tuple[int, int, int]],
    *,
    color_type: int = 2,
    filter_type: int = 0,
) -> None:
    """Write a minimal valid PNG using pure Python stdlib (supports RGB, RGBA, Gray)."""
    if color_type == 2:
        bpp = 3
    elif color_type == 6:
        bpp = 4
    elif color_type == 0:
        bpp = 1
    else:
        raise ValueError(f"Unsupported test color_type: {color_type}")

    stride = width * bpp
    raw_rows: List[bytes] = []
    prev = bytearray(stride)

    for y in range(height):
        cur = bytearray(stride)
        for x in range(width):
            r, g, b = pixel_fn(x, y)
            if color_type == 2:
                i = x * 3
                cur[i] = r & 0xFF
                cur[i + 1] = g & 0xFF
                cur[i + 2] = b & 0xFF
            elif color_type == 6:
                i = x * 4
                cur[i] = r & 0xFF
                cur[i + 1] = g & 0xFF
                cur[i + 2] = b & 0xFF
                cur[i + 3] = 255
            elif color_type == 0:
                cur[x] = int(0.2126 * r + 0.7152 * g + 0.0722 * b) & 0xFF

        if filter_type == 0:
            filt_row = bytes([0]) + bytes(cur)
        elif filter_type == 1:  # Sub
            out = bytearray(stride)
            for i in range(stride):
                left = cur[i - bpp] if i >= bpp else 0
                out[i] = (cur[i] - left) & 0xFF
            filt_row = bytes([1]) + bytes(out)
        elif filter_type == 2:  # Up
            out = bytearray((cur[i] - prev[i]) & 0xFF for i in range(stride))
            filt_row = bytes([2]) + bytes(out)
        elif filter_type == 3:  # Average
            out = bytearray(stride)
            for i in range(stride):
                left = cur[i - bpp] if i >= bpp else 0
                up = prev[i]
                out[i] = (cur[i] - ((left + up) >> 1)) & 0xFF
            filt_row = bytes([3]) + bytes(out)
        elif filter_type == 4:  # Paeth
            out = bytearray(stride)
            for i in range(stride):
                a = cur[i - bpp] if i >= bpp else 0
                b_val = prev[i]
                c = prev[i - bpp] if i >= bpp else 0
                pr = crs._paeth_predictor(a, b_val, c)
                out[i] = (cur[i] - pr) & 0xFF
            filt_row = bytes([4]) + bytes(out)
        else:
            raise ValueError(f"Unsupported filter_type: {filter_type}")

        raw_rows.append(filt_row)
        prev = cur

    ihdr = struct.pack(">IIBBBBB", width, height, 8, color_type, 0, 0, 0)
    idat = zlib.compress(b"".join(raw_rows), level=1)

    png_bytes = (
        crs.PNG_SIGNATURE
        + _png_chunk(b"IHDR", ihdr)
        + _png_chunk(b"IDAT", idat)
        + _png_chunk(b"IEND", b"")
    )
    path.write_bytes(png_bytes)


def _scene_pixel(x: int, y: int) -> Tuple[int, int, int]:
    """Rich synthetic outdoor scene with sky, grass, buildings, and shadow contrast."""
    if y < 60:
        # Sky gradient
        r = 70 + (x * 40) // 320
        g = 130 + (y * 60) // 60
        b = 200
        return (r, g, b)
    if y < 120:
        # Midground rooftops and timber walls
        if (x // 32) % 2 == 0:
            return (160 - (y - 60), 65 + (x % 25), 55)
        return (95 + (x % 40), 75 + (y % 30), 50)
    # Foreground grass, shadow patches, and purple flowers
    if (x * 7 + y * 13) % 29 == 0:
        return (145, 70, 175)
    if (x // 24 + y // 16) % 3 == 0:
        return (35, 65, 30)
    return (65 + (x % 35), 125 + (y % 35), 45)


class TestSyntheticReferenceShot(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.tmp_dir = Path(self.tmp.name)

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def test_valid_synthetic_scene_passes_all_filters(self) -> None:
        for filt in (0, 1, 2, 3, 4):
            p = self.tmp_dir / f"valid_f{filt}.png"
            write_synthetic_png(p, 320, 180, _scene_pixel, color_type=2, filter_type=filt)
            res = crs.check_screenshot(str(p))
            self.assertTrue(res["passed"], f"Filter {filt} failed: {res['reasons']}")
            self.assertEqual(res["candidate"]["width"], 320)
            self.assertEqual(res["candidate"]["height"], 180)

    def test_rgba_and_grayscale_color_types(self) -> None:
        p_rgba = self.tmp_dir / "valid_rgba.png"
        write_synthetic_png(p_rgba, 320, 180, _scene_pixel, color_type=6, filter_type=4)
        res_rgba = crs.check_screenshot(str(p_rgba))
        self.assertTrue(res_rgba["passed"], res_rgba["reasons"])

        p_gray = self.tmp_dir / "valid_gray.png"
        write_synthetic_png(p_gray, 320, 180, _scene_pixel, color_type=0, filter_type=1)
        res_gray = crs.check_screenshot(str(p_gray))
        self.assertTrue(res_gray["passed"], res_gray["reasons"])

    def test_black_image_fails(self) -> None:
        p = self.tmp_dir / "black.png"
        write_synthetic_png(p, 320, 180, lambda x, y: (0, 0, 0))
        res = crs.check_screenshot(str(p))
        self.assertFalse(res["passed"])
        self.assertFalse(res["checks"]["non_black"])
        self.assertFalse(res["checks"]["non_blank"])

    def test_flat_gray_image_fails(self) -> None:
        p = self.tmp_dir / "flat.png"
        write_synthetic_png(p, 320, 180, lambda x, y: (120, 120, 120))
        res = crs.check_screenshot(str(p))
        self.assertFalse(res["passed"])
        self.assertFalse(res["checks"]["non_blank"])

    def test_white_world_synthetic_fails(self) -> None:
        # Mostly bright white world with a small dark HUD bar at top-left
        def white_world_px(x: int, y: int) -> Tuple[int, int, int]:
            if x < 90 and y < 25:
                return (180, 30, 30)
            if x > 260 and y > 130:
                return (40, 140, 210)
            return (248, 248, 246)

        p = self.tmp_dir / "white_world.png"
        write_synthetic_png(p, 320, 180, white_world_px)
        res = crs.check_screenshot(str(p))
        self.assertFalse(res["passed"])
        self.assertFalse(res["checks"]["non_white_world"])

    def test_reference_comparison_pass_and_mismatch(self) -> None:
        ref = self.tmp_dir / "ref.png"
        cand_ok = self.tmp_dir / "cand_ok.png"
        cand_inverted = self.tmp_dir / "cand_inv.png"
        cand_portrait = self.tmp_dir / "cand_portrait.png"

        write_synthetic_png(ref, 320, 180, _scene_pixel)
        # Slightly shifted brightness/warmth at 2x scale (compatible 16:9 aspect)
        write_synthetic_png(
            cand_ok,
            640,
            360,
            lambda x, y: tuple(min(255, c + 6) for c in _scene_pixel(x // 2, y // 2)),
        )
        # Inverted scene should fail correlation/MAD
        write_synthetic_png(
            cand_inverted,
            320,
            180,
            lambda x, y: tuple(255 - c for c in _scene_pixel(x, y)),
        )
        # Incompatible aspect ratio
        write_synthetic_png(cand_portrait, 320, 480, lambda x, y: _scene_pixel(x, y % 180))

        res_ok = crs.check_screenshot(str(cand_ok), str(ref))
        self.assertTrue(res_ok["passed"], res_ok["reasons"])
        self.assertGreater(res_ok["comparison"]["luma_correlation"], 0.95)

        res_exact_fail = crs.check_screenshot(
            str(cand_ok), str(ref), exact_resolution=True
        )
        self.assertFalse(res_exact_fail["passed"])
        self.assertFalse(res_exact_fail["checks"]["aspect_compatible"])

        res_inv = crs.check_screenshot(str(cand_inverted), str(ref))
        self.assertFalse(res_inv["passed"])
        self.assertFalse(res_inv["checks"]["reference_correlation"])

        res_port = crs.check_screenshot(str(cand_portrait), str(ref))
        self.assertFalse(res_port["passed"])
        self.assertFalse(res_port["checks"]["aspect_compatible"])

    def test_cli_json_and_exit_codes(self) -> None:
        good = self.tmp_dir / "good.png"
        bad = self.tmp_dir / "bad.png"
        write_synthetic_png(good, 320, 180, _scene_pixel)
        write_synthetic_png(bad, 320, 180, lambda x, y: (255, 255, 255))

        proc_ok = subprocess.run(
            [sys.executable, str(QA_DIR / "check_reference_shot.py"), str(good)],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(proc_ok.returncode, 0, proc_ok.stderr)
        data_ok = json.loads(proc_ok.stdout)
        self.assertTrue(data_ok["passed"])

        proc_bad = subprocess.run(
            [sys.executable, str(QA_DIR / "check_reference_shot.py"), str(bad)],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(proc_bad.returncode, 1)
        data_bad = json.loads(proc_bad.stdout)
        self.assertFalse(data_bad["passed"])


class TestRealReferenceScreenshots(unittest.TestCase):
    """Read-only validation against local reference PNGs (skipped when absent)."""

    @unittest.skipUnless(REF_DAY_HOT.is_file(), "Local reference PNG not present")
    def test_day_hot_complete_shot_passes_standalone(self) -> None:
        res = crs.check_screenshot(str(REF_DAY_HOT))
        self.assertTrue(res["passed"], res["reasons"])
        self.assertEqual(res["candidate"]["width"], 2048)
        self.assertEqual(res["candidate"]["height"], 1152)
        self.assertTrue(res["checks"]["non_white_world"])
        self.assertTrue(res["checks"]["non_black"])
        self.assertTrue(res["checks"]["non_blank"])

    @unittest.skipUnless(
        REF_DAY_HOT.is_file() and REF_DAY_WARM.is_file(),
        "Local reference PNGs not present",
    )
    def test_day_warm_matches_day_hot_reference(self) -> None:
        res = crs.check_screenshot(str(REF_DAY_WARM), str(REF_DAY_HOT))
        self.assertTrue(res["passed"], res["reasons"])
        self.assertGreater(res["comparison"]["luma_correlation"], 0.80)
        self.assertLess(res["comparison"]["rgb_mad"], 0.15)

    @unittest.skipUnless(
        REF_WHITE_WORLD.is_file() and REF_DAY_HOT.is_file(),
        "Local reference PNGs not present",
    )
    def test_unwarmed_white_world_shot_is_flagged(self) -> None:
        res_standalone = crs.check_screenshot(str(REF_WHITE_WORLD))
        self.assertFalse(res_standalone["passed"])
        self.assertFalse(res_standalone["checks"]["non_white_world"])

        res_vs_ref = crs.check_screenshot(str(REF_WHITE_WORLD), str(REF_DAY_HOT))
        self.assertFalse(res_vs_ref["passed"])
        self.assertFalse(res_vs_ref["checks"]["non_white_world"])
        self.assertFalse(res_vs_ref["checks"]["reference_correlation"])
        self.assertFalse(res_vs_ref["checks"]["reference_rgb_mad"])

    @unittest.skipUnless(REF_NIGHT.is_file(), "Local reference PNG not present")
    def test_night_cooled_shot_passes_standalone(self) -> None:
        res = crs.check_screenshot(str(REF_NIGHT))
        self.assertTrue(res["passed"], res["reasons"])
        self.assertTrue(res["checks"]["non_black"])
        self.assertTrue(res["checks"]["non_white_world"])


if __name__ == "__main__":
    unittest.main()
