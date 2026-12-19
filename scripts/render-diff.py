#!/usr/bin/env python3
"""Pixel comparison and golden acceptance for the render-regression harness.

Pure standard library (zlib/struct only) so it runs wherever the window renders:
no Pillow or ImageMagick on the server or CI runner.

  compare  compare rendered PNGs to committed goldens; exit non-zero when any
           scene exceeds the thresholds, and write diff images for failures.
  accept   copy rendered PNGs over the goldens, writing diff images against the
           previous goldens so an intended visual change can be reviewed first.

A pixel counts as differing when any RGBA channel differs at all (AE). A scene
passes when both the differing-pixel fraction and the largest single-channel
delta stay within the thresholds. The same engine renders every scene here, so
repeated runs are byte-identical; the small tolerances absorb only cross-machine
floating-point/driver noise, not a real visual change.
"""

import argparse
import json
import os
import shutil
import struct
import sys
import zlib


def read_png(path):
    """Decode an 8-bit non-interlaced PNG (gray, RGB, gray+alpha or RGBA) to RGBA."""
    with open(path, "rb") as handle:
        data = handle.read()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError(f"{path}: not a PNG")
    pos = 8
    idat = bytearray()
    width = height = bit_depth = color_type = interlace = None
    while pos < len(data):
        length = struct.unpack(">I", data[pos:pos + 4])[0]
        kind = data[pos + 4:pos + 8]
        body = data[pos + 8:pos + 8 + length]
        pos += 12 + length
        if kind == b"IHDR":
            width, height, bit_depth, color_type, _, _, interlace = struct.unpack(">IIBBBBB", body)
        elif kind == b"IDAT":
            idat += body
        elif kind == b"IEND":
            break
    if bit_depth != 8 or interlace != 0:
        raise ValueError(f"{path}: unsupported PNG (bit depth {bit_depth}, interlace {interlace})")
    channels = {0: 1, 2: 3, 4: 2, 6: 4}.get(color_type)
    if channels is None:
        raise ValueError(f"{path}: unsupported PNG color type {color_type}")
    raw = zlib.decompress(bytes(idat))
    stride = width * channels
    pixels = bytearray(width * height * channels)
    previous = bytearray(stride)
    offset = 0
    for y in range(height):
        filter_type = raw[offset]
        offset += 1
        row = bytearray(raw[offset:offset + stride])
        offset += stride
        if filter_type == 1:
            for i in range(channels, stride):
                row[i] = (row[i] + row[i - channels]) & 255
        elif filter_type == 2:
            for i in range(stride):
                row[i] = (row[i] + previous[i]) & 255
        elif filter_type == 3:
            for i in range(stride):
                left = row[i - channels] if i >= channels else 0
                row[i] = (row[i] + ((left + previous[i]) >> 1)) & 255
        elif filter_type == 4:
            for i in range(stride):
                left = row[i - channels] if i >= channels else 0
                up = previous[i]
                up_left = previous[i - channels] if i >= channels else 0
                pa = abs(up - up_left)
                pb = abs(left - up_left)
                pc = abs(left + up - 2 * up_left)
                if pa <= pb and pa <= pc:
                    predictor = left
                elif pb <= pc:
                    predictor = up
                else:
                    predictor = up_left
                row[i] = (row[i] + predictor) & 255
        elif filter_type != 0:
            raise ValueError(f"{path}: unsupported PNG filter {filter_type}")
        pixels[y * stride:(y + 1) * stride] = row
        previous = row
    if color_type == 6:
        return width, height, bytes(pixels)
    rgba = bytearray(width * height * 4)
    if color_type == 2:
        rgba[0::4] = pixels[0::3]
        rgba[1::4] = pixels[1::3]
        rgba[2::4] = pixels[2::3]
        rgba[3::4] = b"\xff" * (width * height)
    elif color_type == 0:
        rgba[0::4] = pixels[0::1]
        rgba[1::4] = pixels[0::1]
        rgba[2::4] = pixels[0::1]
        rgba[3::4] = b"\xff" * (width * height)
    else:
        rgba[0::4] = pixels[0::2]
        rgba[1::4] = pixels[0::2]
        rgba[2::4] = pixels[0::2]
        rgba[3::4] = pixels[1::2]
    return width, height, bytes(rgba)


def write_png_rgb(path, width, height, rgb):
    """Write an RGB PNG with filter 0."""
    raw = bytearray()
    stride = width * 3
    for y in range(height):
        raw.append(0)
        raw += rgb[y * stride:(y + 1) * stride]

    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body) & 0xffffffff)

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    data = (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
            + chunk(b"IDAT", zlib.compress(bytes(raw), 9)) + chunk(b"IEND", b""))
    with open(path, "wb") as handle:
        handle.write(data)


def rgba_to_rgb(pixels, width, height):
    count = width * height
    out = bytearray(count * 3)
    out[0::3] = pixels[0::4]
    out[1::3] = pixels[1::4]
    out[2::3] = pixels[2::4]
    return bytes(out)


def compare_images(golden, rendered):
    gw, gh, gp = golden
    rw, rh, rp = rendered
    if (gw, gh) != (rw, rh):
        return {
            "size_mismatch": True,
            "golden_size": [gw, gh],
            "rendered_size": [rw, rh],
            "diff_pixels": gw * gh,
            "total_pixels": gw * gh,
            "diff_fraction": 1.0,
            "max_delta": 255,
            "bbox": None,
            "mask": None,
        }
    if gp == rp:
        return {
            "size_mismatch": False,
            "diff_pixels": 0,
            "total_pixels": gw * gh,
            "diff_fraction": 0.0,
            "max_delta": 0,
            "bbox": None,
            "mask": None,
        }
    width, height = gw, gh
    total = width * height
    mask = bytearray(total)
    diff_pixels = 0
    max_delta = 0
    x0, y0, x1, y1 = width, height, -1, -1
    for index in range(total):
        base = index * 4
        da = abs(gp[base] - rp[base])
        db = abs(gp[base + 1] - rp[base + 1])
        dc = abs(gp[base + 2] - rp[base + 2])
        dd = abs(gp[base + 3] - rp[base + 3])
        delta = da if da >= db else db
        if dc > delta:
            delta = dc
        if dd > delta:
            delta = dd
        if delta:
            diff_pixels += 1
            mask[index] = 1
            if delta > max_delta:
                max_delta = delta
            x = index % width
            y = index // width
            if x < x0:
                x0 = x
            if x > x1:
                x1 = x
            if y < y0:
                y0 = y
            if y > y1:
                y1 = y
    bbox = [x0, y0, x1 - x0 + 1, y1 - y0 + 1] if diff_pixels else None
    return {
        "size_mismatch": False,
        "diff_pixels": diff_pixels,
        "total_pixels": total,
        "diff_fraction": diff_pixels / total,
        "max_delta": max_delta,
        "bbox": bbox,
        "mask": mask,
    }


def write_side_by_side(path, golden, rendered, gap=4):
    gw, gh, gp = golden
    rw, rh, rp = rendered
    width = max(gw, rw)
    height = max(gh, rh)
    out_width = width * 2 + gap
    divider = bytes((60, 60, 64)) * gap
    backdrop = bytes((9, 9, 10)) * width
    out = bytearray()
    g_rgb = rgba_to_rgb(gp, gw, gh)
    r_rgb = rgba_to_rgb(rp, rw, rh)
    for y in range(height):
        if y < gh:
            left = g_rgb[y * gw * 3:(y + 1) * gw * 3] + bytes((9, 9, 10)) * (width - gw)
        else:
            left = backdrop
        if y < rh:
            right = r_rgb[y * rw * 3:(y + 1) * rw * 3] + bytes((9, 9, 10)) * (width - rw)
        else:
            right = backdrop
        out += left + divider + right
    write_png_rgb(path, out_width, height, bytes(out))


def write_diff_image(path, golden, result):
    gw, gh, gp = golden
    total = gw * gh
    width, height = gw, gh
    base = bytearray(rgba_to_rgb(gp, gw, gh))
    base = bytearray(bytes(base).translate(bytes((value // 4) for value in range(256))))
    mask = result.get("mask")
    if mask is not None:
        for index in range(total):
            if mask[index]:
                offset = index * 3
                base[offset:offset + 3] = b"\xff\x48\x40"
    bbox = result.get("bbox")
    if bbox:
        x, y, w, h = bbox
        yellow = b"\xff\xdc\x3c"
        for xx in range(max(0, x), min(width, x + w)):
            for yy in (y, y + h - 1):
                if 0 <= yy < height:
                    offset = (yy * width + xx) * 3
                    base[offset:offset + 3] = yellow
        for yy in range(max(0, y), min(height, y + h)):
            for xx in (x, x + w - 1):
                if 0 <= xx < width:
                    offset = (yy * width + xx) * 3
                    base[offset:offset + 3] = yellow
    write_png_rgb(path, width, height, bytes(base))


def scene_names(directory, requested):
    if requested:
        return [name.strip() for name in requested.split(",") if name.strip()]
    if not os.path.isdir(directory):
        return []
    return sorted(name[:-4] for name in os.listdir(directory) if name.endswith(".png"))


def format_bbox(bbox):
    if not bbox:
        return "-"
    return f"x={bbox[0]} y={bbox[1]} w={bbox[2]} h={bbox[3]}"


def artifact_paths(out_dir, scene):
    return {
        "actual": os.path.join(out_dir, f"{scene}-actual.png"),
        "side_by_side": os.path.join(out_dir, f"{scene}-side-by-side.png"),
        "diff": os.path.join(out_dir, f"{scene}-diff.png"),
    }


def clear_artifacts(out_dir, scene):
    for path in artifact_paths(out_dir, scene).values():
        try:
            os.remove(path)
        except FileNotFoundError:
            pass


def write_artifacts(out_dir, scene, golden_path, rendered_path, golden, rendered, result):
    os.makedirs(out_dir, exist_ok=True)
    paths = artifact_paths(out_dir, scene)
    shutil.copyfile(rendered_path, paths["actual"])
    write_side_by_side(paths["side_by_side"], golden, rendered)
    if golden is not None:
        write_diff_image(paths["diff"], golden, result)
    return [paths["actual"], paths["side_by_side"]] + ([paths["diff"]] if golden is not None else [])


def passes(result, max_fraction, max_delta):
    if result.get("size_mismatch"):
        return False
    return result["diff_fraction"] <= max_fraction and result["max_delta"] <= max_delta


def run_compare(args):
    goldens = args.goldens
    rendered = args.rendered
    out_dir = args.out
    os.makedirs(out_dir, exist_ok=True)
    scenes = scene_names(rendered, args.scenes)
    if not scenes:
        print(f"render-diff: no rendered PNGs in {rendered}", file=sys.stderr)
        return 2
    rows = []
    failed = 0
    header = f"{'scene':<28} {'status':<7} {'AE':>8} {'fraction':>10} {'maxDelta':>8}  bbox"
    print(header)
    print("-" * len(header))
    for scene in scenes:
        clear_artifacts(out_dir, scene)
        rendered_path = os.path.join(rendered, f"{scene}.png")
        golden_path = os.path.join(goldens, f"{scene}.png")
        row = {"scene": scene, "status": "fail"}
        if not os.path.exists(rendered_path):
            row["error"] = "rendered PNG is missing"
            failed += 1
            rows.append(row)
            print(f"{scene:<28} {'FAIL':<7} {'-':>8} {'-':>10} {'-':>8}  rendered PNG missing")
            continue
        if not os.path.exists(golden_path):
            row["error"] = "golden PNG is missing"
            failed += 1
            rows.append(row)
            print(f"{scene:<28} {'FAIL':<7} {'-':>8} {'-':>10} {'-':>8}  golden PNG missing (use --update to accept)")
            continue
        golden = read_png(golden_path)
        rendered_image = read_png(rendered_path)
        result = compare_images(golden, rendered_image)
        ok = passes(result, args.max_fraction, args.max_delta)
        if result.get("size_mismatch"):
            row.update({
                "golden_size": result["golden_size"],
                "rendered_size": result["rendered_size"],
                "error": "size mismatch",
            })
            status_text = f"size {result['golden_size']} != {result['rendered_size']}"
        else:
            row.update({
                "diff_pixels": result["diff_pixels"],
                "total_pixels": result["total_pixels"],
                "diff_fraction": round(result["diff_fraction"], 8),
                "max_delta": result["max_delta"],
                "bbox": result["bbox"],
            })
            status_text = format_bbox(result["bbox"])
        row["status"] = "pass" if ok else "fail"
        if not ok:
            failed += 1
            row["artifacts"] = write_artifacts(
                out_dir, scene, golden_path, rendered_path, golden, rendered_image, result
            )
        rows.append(row)
        label = "ok" if ok else "DRIFT"
        if result.get("size_mismatch"):
            print(f"{scene:<28} {label:<7} {'-':>8} {'-':>10} {'-':>8}  {status_text}")
        else:
            print(f"{scene:<28} {label:<7} {result['diff_pixels']:>8} "
                  f"{result['diff_fraction']:>10.6f} {result['max_delta']:>8}  {status_text}")
    report = {
        "mode": "compare",
        "thresholds": {"max_fraction": args.max_fraction, "max_delta": args.max_delta},
        "passed": len(scenes) - failed,
        "failed": failed,
        "scenes": rows,
    }
    with open(os.path.join(out_dir, "report.json"), "w", encoding="utf-8") as handle:
        json.dump(report, handle, indent=2)
        handle.write("\n")
    print()
    print(f"render-diff: {len(scenes)} scenes, {len(scenes) - failed} passed, {failed} failed "
          f"(thresholds: differing fraction <= {args.max_fraction}, max channel delta <= {args.max_delta})")
    if failed:
        print(f"render-diff: drifted scenes: {', '.join(row['scene'] for row in rows if row['status'] == 'fail')}")
        print(f"render-diff: diff artifacts in {out_dir}")
        return 1
    return 0


def run_accept(args):
    goldens = args.goldens
    rendered = args.rendered
    out_dir = args.out
    os.makedirs(goldens, exist_ok=True)
    os.makedirs(out_dir, exist_ok=True)
    scenes = scene_names(rendered, args.scenes)
    if not scenes:
        print(f"render-diff: no rendered PNGs in {rendered}", file=sys.stderr)
        return 2
    rows = []
    changed = 0
    missing = 0
    for scene in scenes:
        clear_artifacts(out_dir, scene)
        rendered_path = os.path.join(rendered, f"{scene}.png")
        golden_path = os.path.join(goldens, f"{scene}.png")
        row = {"scene": scene, "action": "unchanged"}
        if not os.path.exists(rendered_path):
            row["action"] = "missing"
            missing += 1
            rows.append(row)
            print(f"{scene:<28} MISSING rendered PNG")
            continue
        rendered_image = read_png(rendered_path)
        if not os.path.exists(golden_path):
            shutil.copyfile(rendered_path, golden_path)
            row["action"] = "added"
            changed += 1
            print(f"{scene:<28} ADDED")
            rows.append(row)
            continue
        golden = read_png(golden_path)
        result = compare_images(golden, rendered_image)
        if not result.get("size_mismatch") and result["diff_pixels"] == 0:
            row["action"] = "unchanged"
            rows.append(row)
            print(f"{scene:<28} UNCHANGED")
            continue
        row.update({
            "action": "updated",
            "diff_pixels": result["diff_pixels"],
            "diff_fraction": round(result["diff_fraction"], 8),
            "max_delta": result["max_delta"],
            "bbox": result["bbox"],
        })
        row["artifacts"] = write_artifacts(
            out_dir, scene, golden_path, rendered_path, golden, rendered_image, result
        )
        shutil.copyfile(rendered_path, golden_path)
        changed += 1
        rows.append(row)
        if result.get("size_mismatch"):
            print(f"{scene:<28} UPDATED (size {result['golden_size']} -> {result['rendered_size']})")
        else:
            print(f"{scene:<28} UPDATED AE={result['diff_pixels']} "
                  f"fraction={result['diff_fraction']:.6f} maxDelta={result['max_delta']} "
                  f"{format_bbox(result['bbox'])}")
    extras = sorted(
        name[:-4] for name in os.listdir(goldens)
        if name.endswith(".png") and name[:-4] not in scenes
    )
    for scene in extras:
        print(f"{scene:<28} NOT IN RENDERED SET (golden left untouched)")
    report = {
        "mode": "accept",
        "changed": changed,
        "missing": missing,
        "extras": extras,
        "scenes": rows,
    }
    with open(os.path.join(out_dir, "accept.json"), "w", encoding="utf-8") as handle:
        json.dump(report, handle, indent=2)
        handle.write("\n")
    print()
    print(f"render-diff: accepted {len(scenes)} scenes ({changed} changed, {missing} missing)"
          + (f"; review diff images in {out_dir}" if changed else ""))
    return 0 if missing == 0 else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    for name in ("compare", "accept"):
        cmd = sub.add_parser(name)
        cmd.add_argument("--goldens", required=True)
        cmd.add_argument("--rendered", required=True)
        cmd.add_argument("--out", required=True)
        cmd.add_argument("--scenes", default="")
        cmd.add_argument("--max-fraction", type=float, default=0.0005)
        cmd.add_argument("--max-delta", type=int, default=2)
    args = parser.parse_args()
    if args.command == "compare":
        return run_compare(args)
    return run_accept(args)


if __name__ == "__main__":
    sys.exit(main())
