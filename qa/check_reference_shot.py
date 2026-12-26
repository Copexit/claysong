#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Validate candidate PNG screenshots for Claysong QA and reference checks.

Pure Python 3 standard library implementation (no Pillow/OpenCV required).
Parses PNG chunks (IHDR/PLTE/IDAT/IEND) via struct + zlib directly.
"""

from __future__ import annotations

import argparse
import json
import math
import os
import struct
import sys
import zlib
from dataclasses import dataclass
from typing import Any, Dict, List, Optional, Sequence, Tuple

PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"


class PngDecodeError(ValueError):
    """Raised when a PNG file is invalid or uses an unsupported format."""


@dataclass
class DecodedImage:
    width: int
    height: int
    bit_depth: int
    color_type: int
    rgb: bytearray  # Flat RGB bytes: width * height * 3


def _paeth_predictor(a: int, b: int, c: int) -> int:
    p = a + b - c
    pa = abs(p - a)
    pb = abs(p - b)
    pc = abs(p - c)
    if pa <= pb and pa <= pc:
        return a
    if pb <= pc:
        return b
    return c


def _unfilter_scanlines(
    raw: bytes, width: int, height: int, bpp: int, stride: int
) -> List[bytearray]:
    """Unfilter PNG scanlines for filter types 0..4."""
    expected_len = height * (1 + stride)
    if len(raw) < expected_len:
        raise PngDecodeError(
            f"Decompressed IDAT too short: got {len(raw)}, expected {expected_len}"
        )

    rows: List[bytearray] = []
    prev = bytearray(stride)
    pos = 0
    mv = memoryview(raw)

    for _ in range(height):
        filt = raw[pos]
        pos += 1
        src = mv[pos : pos + stride]
        pos += stride

        if filt == 0:  # None
            cur = bytearray(src)
        elif filt == 1:  # Sub
            cur = bytearray(src)
            for i in range(bpp, stride):
                cur[i] = (cur[i] + cur[i - bpp]) & 0xFF
        elif filt == 2:  # Up
            cur = bytearray((s + p) & 0xFF for s, p in zip(src, prev))
        elif filt == 3:  # Average
            cur = bytearray(stride)
            for i in range(bpp):
                cur[i] = (src[i] + (prev[i] >> 1)) & 0xFF
            for i in range(bpp, stride):
                cur[i] = (src[i] + ((cur[i - bpp] + prev[i]) >> 1)) & 0xFF
        elif filt == 4:  # Paeth
            cur = bytearray(stride)
            for i in range(bpp):
                # a = 0, c = 0 -> paeth(0, b, 0) = b
                cur[i] = (src[i] + prev[i]) & 0xFF
            for i in range(bpp, stride):
                a = cur[i - bpp]
                b = prev[i]
                c = prev[i - bpp]
                p = a + b - c
                pa = p - a if p >= a else a - p
                pb = p - b if p >= b else b - p
                pc = p - c if p >= c else c - p
                if pa <= pb and pa <= pc:
                    pr = a
                elif pb <= pc:
                    pr = b
                else:
                    pr = c
                cur[i] = (src[i] + pr) & 0xFF
        else:
            raise PngDecodeError(f"Unknown PNG filter type: {filt}")

        rows.append(cur)
        prev = cur

    return rows


def decode_png_sampled_grid(
    path: str, sample_w: int = 160, sample_h: int = 90
) -> Tuple[int, int, int, int, int, int, List[Tuple[int, int, int]]]:
    """Decode a PNG and return header metadata plus a uniformly sampled RGB grid.

    Returns: (width, height, bit_depth, color_type, grid_w, grid_h, pixels_rgb)
    """
    with open(path, "rb") as f:
        data = f.read()

    if len(data) < 8 or data[:8] != PNG_SIGNATURE:
        raise PngDecodeError("Invalid PNG signature")

    offset = 8
    width = height = bit_depth = color_type = compression = filter_method = interlace = 0
    ihdr_seen = False
    palette: Optional[bytes] = None
    idat_parts: List[bytes] = []

    data_len = len(data)
    while offset + 8 <= data_len:
        length, chunk_type = struct.unpack(">I4s", data[offset : offset + 8])
        offset += 8
        if offset + length + 4 > data_len:
            raise PngDecodeError(f"Truncated PNG chunk: {chunk_type!r}")
        chunk_data = data[offset : offset + length]
        offset += length + 4  # skip CRC

        if chunk_type == b"IHDR":
            if length != 13:
                raise PngDecodeError(f"Invalid IHDR length: {length}")
            (
                width,
                height,
                bit_depth,
                color_type,
                compression,
                filter_method,
                interlace,
            ) = struct.unpack(">IIBBBBB", chunk_data)
            ihdr_seen = True
        elif chunk_type == b"PLTE":
            palette = chunk_data
        elif chunk_type == b"IDAT":
            idat_parts.append(chunk_data)
        elif chunk_type == b"IEND":
            break

    if not ihdr_seen:
        raise PngDecodeError("Missing IHDR chunk")
    if width <= 0 or height <= 0:
        raise PngDecodeError(f"Invalid dimensions: {width}x{height}")
    if compression != 0 or filter_method != 0:
        raise PngDecodeError(
            f"Unsupported PNG compression/filter: {compression}/{filter_method}"
        )
    if interlace != 0:
        raise PngDecodeError("Interlaced PNGs are not supported")
    if bit_depth not in (8, 16):
        raise PngDecodeError(f"Unsupported bit depth: {bit_depth} (expected 8 or 16)")

    channels_map = {0: 1, 2: 3, 3: 1, 4: 2, 6: 4}
    if color_type not in channels_map:
        raise PngDecodeError(f"Unsupported color type: {color_type}")
    if color_type == 3 and (palette is None or bit_depth != 8):
        raise PngDecodeError("Indexed PNG requires 8-bit depth and PLTE chunk")

    channels = channels_map[color_type]
    bytes_per_channel = bit_depth // 8
    bpp = channels * bytes_per_channel
    stride = width * bpp

    try:
        raw = zlib.decompress(b"".join(idat_parts))
    except zlib.error as exc:
        raise PngDecodeError(f"Failed to decompress IDAT: {exc}") from exc

    rows = _unfilter_scanlines(raw, width, height, bpp, stride)

    gw = min(sample_w, width)
    gh = min(sample_h, height)

    # Precompute sample coordinates (center of each cell)
    xs = [min(width - 1, int((gx + 0.5) * width / gw)) for gx in range(gw)]
    ys = [min(height - 1, int((gy + 0.5) * height / gh)) for gy in range(gh)]

    pixels: List[Tuple[int, int, int]] = []
    for y in ys:
        row = rows[y]
        if color_type == 2 and bit_depth == 8:
            for x in xs:
                i = x * 3
                pixels.append((row[i], row[i + 1], row[i + 2]))
        elif color_type == 6 and bit_depth == 8:
            for x in xs:
                i = x * 4
                pixels.append((row[i], row[i + 1], row[i + 2]))
        elif color_type == 0 and bit_depth == 8:
            for x in xs:
                v = row[x]
                pixels.append((v, v, v))
        elif color_type == 4 and bit_depth == 8:
            for x in xs:
                v = row[x * 2]
                pixels.append((v, v, v))
        elif color_type == 3 and palette is not None:
            pal_len = len(palette)
            for x in xs:
                idx = row[x] * 3
                if idx + 2 < pal_len:
                    pixels.append((palette[idx], palette[idx + 1], palette[idx + 2]))
                else:
                    pixels.append((0, 0, 0))
        elif bit_depth == 16:
            # High byte of big-endian 16-bit sample maps directly to 0..255
            for x in xs:
                i = x * bpp
                if color_type in (0, 4):
                    v = row[i]
                    pixels.append((v, v, v))
                else:
                    pixels.append((row[i], row[i + 2], row[i + 4]))

    return width, height, bit_depth, color_type, gw, gh, pixels


def _compute_metrics(pixels: Sequence[Tuple[int, int, int]]) -> Dict[str, Any]:
    n = len(pixels)
    if n == 0:
        raise ValueError("Empty pixel grid")

    sum_luma = 0.0
    sum_luma_sq = 0.0
    sum_chroma = 0.0
    dark_count = 0
    bright_count = 0
    near_white_count = 0
    low_sat_bright_count = 0
    hist = [0] * 16

    for r, g, b in pixels:
        luma = 0.2126 * r + 0.7152 * g + 0.0722 * b
        sum_luma += luma
        sum_luma_sq += luma * luma

        mx = r if r >= g and r >= b else (g if g >= b else b)
        mn = r if r <= g and r <= b else (g if g <= b else b)
        chroma = mx - mn
        sum_chroma += chroma

        if luma <= 12.0:
            dark_count += 1
        if luma >= 235.0:
            bright_count += 1
        if r >= 225 and g >= 225 and b >= 225:
            near_white_count += 1
        if luma >= 200.0 and chroma <= 25:
            low_sat_bright_count += 1

        bin_idx = int(luma * 16.0 / 256.0)
        if bin_idx > 15:
            bin_idx = 15
        hist[bin_idx] += 1

    mean_luma = sum_luma / n
    var_luma = max(0.0, (sum_luma_sq / n) - (mean_luma * mean_luma))
    std_luma = math.sqrt(var_luma)
    mean_chroma = sum_chroma / n

    entropy = 0.0
    hist_norm: List[float] = []
    for count in hist:
        p = count / n
        hist_norm.append(round(p, 4))
        if p > 0.0:
            entropy -= p * math.log2(p)

    return {
        "sample_count": n,
        "mean_luma": round(mean_luma, 3),
        "std_luma": round(std_luma, 3),
        "mean_chroma": round(mean_chroma, 3),
        "dark_fraction": round(dark_count / n, 4),
        "bright_fraction": round(bright_count / n, 4),
        "near_white_fraction": round(near_white_count / n, 4),
        "low_sat_bright_fraction": round(low_sat_bright_count / n, 4),
        "histogram_entropy_bits": round(entropy, 4),
        "luma_histogram_16": hist_norm,
    }


def _downsample_grid(
    pixels: Sequence[Tuple[int, int, int]],
    src_w: int,
    src_h: int,
    dst_w: int = 32,
    dst_h: int = 18,
) -> List[Tuple[float, float, float]]:
    """Average-pool a sampled RGB grid down to dst_w x dst_h."""
    out: List[Tuple[float, float, float]] = []
    for dy in range(dst_h):
        y0 = int(dy * src_h / dst_h)
        y1 = max(y0 + 1, int((dy + 1) * src_h / dst_h))
        for dx in range(dst_w):
            x0 = int(dx * src_w / dst_w)
            x1 = max(x0 + 1, int((dx + 1) * src_w / dst_w))
            sr = sg = sb = 0.0
            cnt = 0
            for y in range(y0, min(y1, src_h)):
                row_off = y * src_w
                for x in range(x0, min(x1, src_w)):
                    r, g, b = pixels[row_off + x]
                    sr += r
                    sg += g
                    sb += b
                    cnt += 1
            if cnt == 0:
                out.append((0.0, 0.0, 0.0))
            else:
                out.append((sr / cnt, sg / cnt, sb / cnt))
    return out


def _compare_grids(
    cand_grid: Sequence[Tuple[float, float, float]],
    ref_grid: Sequence[Tuple[float, float, float]],
) -> Dict[str, float]:
    n = len(cand_grid)
    if n == 0 or n != len(ref_grid):
        raise ValueError("Grid size mismatch")

    cand_luma = [0.2126 * r + 0.7152 * g + 0.0722 * b for r, g, b in cand_grid]
    ref_luma = [0.2126 * r + 0.7152 * g + 0.0722 * b for r, g, b in ref_grid]

    mean_c = sum(cand_luma) / n
    mean_r = sum(ref_luma) / n

    cov = 0.0
    var_c = 0.0
    var_r = 0.0
    luma_abs_sum = 0.0
    rgb_abs_sum = 0.0

    for i in range(n):
        dc = cand_luma[i] - mean_c
        dr = ref_luma[i] - mean_r
        cov += dc * dr
        var_c += dc * dc
        var_r += dr * dr
        luma_abs_sum += abs(cand_luma[i] - ref_luma[i])

        cr, cg, cb = cand_grid[i]
        rr, rg, rb = ref_grid[i]
        rgb_abs_sum += abs(cr - rr) + abs(cg - rg) + abs(cb - rb)

    denom = math.sqrt(var_c * var_r)
    if denom <= 1e-9:
        corr = 0.0
    else:
        corr = cov / denom

    luma_mad = luma_abs_sum / (n * 255.0)
    rgb_mad = rgb_abs_sum / (n * 3.0 * 255.0)

    return {
        "luma_correlation": round(corr, 4),
        "luma_mad": round(luma_mad, 4),
        "rgb_mad": round(rgb_mad, 4),
    }


def check_screenshot(
    candidate_path: str,
    reference_path: Optional[str] = None,
    *,
    min_width: int = 320,
    min_height: int = 180,
    exact_resolution: bool = False,
    aspect_tolerance: float = 0.03,
    min_std_luma: float = 10.0,
    min_entropy: float = 1.2,
    max_dark_fraction: float = 0.90,
    max_white_fraction: float = 0.35,
    max_low_sat_bright_fraction: float = 0.40,
    min_correlation: float = 0.50,
    max_rgb_mad: float = 0.28,
) -> Dict[str, Any]:
    """Validate a candidate PNG screenshot and return a structured result dict."""
    reasons: List[str] = []
    checks: Dict[str, bool] = {}

    if not os.path.isfile(candidate_path):
        return {
            "passed": False,
            "candidate": candidate_path,
            "reference": reference_path,
            "reasons": [f"Candidate file not found: {candidate_path}"],
            "checks": {},
        }

    try:
        cw, ch, cbd, cct, cgw, cgh, cpixels = decode_png_sampled_grid(candidate_path)
    except Exception as exc:
        return {
            "passed": False,
            "candidate": candidate_path,
            "reference": reference_path,
            "reasons": [f"Failed to decode candidate PNG: {exc}"],
            "checks": {"png_valid": False},
        }

    checks["png_valid"] = True
    metrics = _compute_metrics(cpixels)
    cand_aspect = cw / ch

    # Resolution sanity
    res_ok = cw >= min_width and ch >= min_height
    checks["min_resolution"] = res_ok
    if not res_ok:
        reasons.append(
            f"Candidate resolution {cw}x{ch} is below minimum {min_width}x{min_height}"
        )

    # Non-blank / non-flat check
    non_blank_ok = (
        metrics["std_luma"] >= min_std_luma
        and metrics["histogram_entropy_bits"] >= min_entropy
    )
    checks["non_blank"] = non_blank_ok
    if not non_blank_ok:
        reasons.append(
            f"Image appears blank or flat (std_luma={metrics['std_luma']}, "
            f"entropy={metrics['histogram_entropy_bits']})"
        )

    # Non-black check
    non_black_ok = metrics["dark_fraction"] <= max_dark_fraction
    checks["non_black"] = non_black_ok
    if not non_black_ok:
        reasons.append(
            f"Image is mostly black (dark_fraction={metrics['dark_fraction']} > {max_dark_fraction})"
        )

    # Non-white-world / unwarmed shader check
    non_white_world_ok = (
        metrics["near_white_fraction"] <= max_white_fraction
        and metrics["low_sat_bright_fraction"] <= max_low_sat_bright_fraction
    )
    checks["non_white_world"] = non_white_world_ok
    if not non_white_world_ok:
        reasons.append(
            "Image looks like an unwarmed white-world or washed-out frame "
            f"(near_white_fraction={metrics['near_white_fraction']}, "
            f"low_sat_bright_fraction={metrics['low_sat_bright_fraction']})"
        )

    result: Dict[str, Any] = {
        "passed": False,
        "candidate": {
            "path": candidate_path,
            "width": cw,
            "height": ch,
            "bit_depth": cbd,
            "color_type": cct,
            "aspect_ratio": round(cand_aspect, 4),
        },
        "metrics": metrics,
        "checks": checks,
        "reasons": reasons,
    }

    if reference_path is not None:
        if not os.path.isfile(reference_path):
            checks["reference_valid"] = False
            reasons.append(f"Reference file not found: {reference_path}")
        else:
            try:
                rw, rh, rbd, rct, rgw, rgh, rpixels = decode_png_sampled_grid(
                    reference_path
                )
            except Exception as exc:
                checks["reference_valid"] = False
                reasons.append(f"Failed to decode reference PNG: {exc}")
            else:
                checks["reference_valid"] = True
                ref_aspect = rw / rh
                aspect_diff = abs(cand_aspect - ref_aspect) / ref_aspect

                if exact_resolution:
                    aspect_ok = (cw == rw) and (ch == rh)
                else:
                    aspect_ok = aspect_diff <= aspect_tolerance

                checks["aspect_compatible"] = aspect_ok
                if not aspect_ok:
                    reasons.append(
                        f"Resolution/aspect mismatch: candidate {cw}x{ch} "
                        f"(aspect {cand_aspect:.4f}) vs reference {rw}x{rh} "
                        f"(aspect {ref_aspect:.4f})"
                    )

                cand_grid = _downsample_grid(cpixels, cgw, cgh, 32, 18)
                ref_grid = _downsample_grid(rpixels, rgw, rgh, 32, 18)
                comp = _compare_grids(cand_grid, ref_grid)

                corr_ok = comp["luma_correlation"] >= min_correlation
                mad_ok = comp["rgb_mad"] <= max_rgb_mad
                checks["reference_correlation"] = corr_ok
                checks["reference_rgb_mad"] = mad_ok

                if not corr_ok:
                    reasons.append(
                        f"Reference luma correlation too low: "
                        f"{comp['luma_correlation']} < {min_correlation}"
                    )
                if not mad_ok:
                    reasons.append(
                        f"Reference RGB MAD too high: {comp['rgb_mad']} > {max_rgb_mad}"
                    )

                result["reference"] = {
                    "path": reference_path,
                    "width": rw,
                    "height": rh,
                    "bit_depth": rbd,
                    "color_type": rct,
                    "aspect_ratio": round(ref_aspect, 4),
                }
                result["comparison"] = comp

    result["passed"] = len(reasons) == 0 and all(checks.values())
    return result


def build_arg_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Validate a candidate PNG screenshot against sanity checks and an optional reference PNG."
    )
    parser.add_argument("candidate", help="Path to candidate PNG screenshot")
    parser.add_argument(
        "--reference",
        "-r",
        default=None,
        help="Optional path to reference PNG screenshot for comparison",
    )
    parser.add_argument(
        "--exact-resolution",
        action="store_true",
        help="Require exact width and height match against reference",
    )
    parser.add_argument(
        "--aspect-tolerance",
        type=float,
        default=0.03,
        help="Maximum relative aspect-ratio difference vs reference (default: 0.03)",
    )
    parser.add_argument(
        "--min-width", type=int, default=320, help="Minimum candidate width (default: 320)"
    )
    parser.add_argument(
        "--min-height", type=int, default=180, help="Minimum candidate height (default: 180)"
    )
    parser.add_argument(
        "--min-std-luma",
        type=float,
        default=10.0,
        help="Minimum luminance standard deviation (default: 10.0)",
    )
    parser.add_argument(
        "--min-entropy",
        type=float,
        default=1.2,
        help="Minimum 16-bin luminance histogram entropy in bits (default: 1.2)",
    )
    parser.add_argument(
        "--max-dark-fraction",
        type=float,
        default=0.90,
        help="Maximum fraction of near-black pixels (default: 0.90)",
    )
    parser.add_argument(
        "--max-white-fraction",
        type=float,
        default=0.35,
        help="Maximum fraction of near-white pixels (default: 0.35)",
    )
    parser.add_argument(
        "--max-low-sat-bright-fraction",
        type=float,
        default=0.40,
        help="Maximum fraction of bright low-saturation pixels (default: 0.40)",
    )
    parser.add_argument(
        "--min-correlation",
        type=float,
        default=0.50,
        help="Minimum Pearson luma correlation vs reference (default: 0.50)",
    )
    parser.add_argument(
        "--max-rgb-mad",
        type=float,
        default=0.28,
        help="Maximum normalized RGB MAD vs reference (default: 0.28)",
    )
    parser.add_argument(
        "--json-out",
        default=None,
        help="Optional path to write JSON report in addition to stdout",
    )
    return parser


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = build_arg_parser()
    args = parser.parse_args(argv)

    result = check_screenshot(
        args.candidate,
        args.reference,
        min_width=args.min_width,
        min_height=args.min_height,
        exact_resolution=args.exact_resolution,
        aspect_tolerance=args.aspect_tolerance,
        min_std_luma=args.min_std_luma,
        min_entropy=args.min_entropy,
        max_dark_fraction=args.max_dark_fraction,
        max_white_fraction=args.max_white_fraction,
        max_low_sat_bright_fraction=args.max_low_sat_bright_fraction,
        min_correlation=args.min_correlation,
        max_rgb_mad=args.max_rgb_mad,
    )

    payload = json.dumps(result, indent=2)
    print(payload)

    if args.json_out:
        with open(args.json_out, "w", encoding="utf-8") as f:
            f.write(payload + "\n")

    return 0 if result["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
