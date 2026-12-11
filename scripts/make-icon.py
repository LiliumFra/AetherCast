#!/usr/bin/env python3
"""Render the AetherCast SVG with Inkscape and package desktop icons with Pillow."""
import argparse
from io import BytesIO
from pathlib import Path
import struct
import subprocess
import tempfile

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
BRAND = ROOT / "resources" / "brand"
SOURCE = BRAND / "aethercast-mark.svg"
SIZES = (16, 24, 32, 48, 64, 128, 256, 512, 1024)
ICNS_TYPES = {
    b"icp4": 16, b"icp5": 32, b"icp6": 64, b"ic07": 128, b"ic08": 256,
    b"ic09": 512, b"ic10": 1024, b"ic11": 32, b"ic12": 64,
    b"ic13": 256, b"ic14": 512,
}


def png_bytes(img):
    stream = BytesIO()
    img.save(stream, format="PNG", optimize=True)
    return stream.getvalue()


def write_icons(target, images):
    sizes = (16, 24, 32, 48, 64, 128, 256)
    directory_offset = 6 + 16 * len(sizes)
    entries, payload = [], []
    for size in sizes:
        png = png_bytes(images[size])
        encoded_size = size % 256  # ICO encodes 256px as zero.
        entries.append(struct.pack("<BBBBHHII", encoded_size, encoded_size, 0, 0, 1, 32, len(png), directory_offset))
        payload.append(png)
        directory_offset += len(png)
    target.joinpath("aethercast.ico").write_bytes(
        struct.pack("<HHH", 0, 1, len(sizes)) + b"".join(entries + payload)
    )
    images[256].save(target / "aethercast-256.png", optimize=True)
    chunks = []
    png_by_size = {size: png_bytes(images[size]) for size in set(ICNS_TYPES.values())}
    for code, size in ICNS_TYPES.items():
        png = png_by_size[size]
        chunks.append(code + struct.pack(">I", 8 + len(png)) + png)
    body = b"".join(chunks)
    target.joinpath("AppIcon.icns").write_bytes(b"icns" + struct.pack(">I", 8 + len(body)) + body)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", type=Path, help="stage all icon outputs in this directory")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        images = {}
        for size in SIZES:
            png = Path(tmp) / f"{size}.png"
            subprocess.run(
                ["inkscape", str(SOURCE), f"--export-width={size}", f"--export-height={size}",
                 f"--export-filename={png}"],
                check=True,
            )
            with Image.open(png) as image:
                images[size] = image.convert("RGBA")
        target = args.output_dir or Path(tmp)
        target.mkdir(parents=True, exist_ok=True)
        write_icons(target, images)
        if args.output_dir is None:
            for filename in ("aethercast.ico", "aethercast-256.png"):
                (BRAND / filename).write_bytes((target / filename).read_bytes())
            (ROOT / "resources" / "AppIcon.icns").write_bytes((target / "AppIcon.icns").read_bytes())


if __name__ == "__main__":
    main()
