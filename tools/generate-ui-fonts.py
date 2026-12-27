#!/usr/bin/env python3
"""Rasterize pinned Inter glyphs offline for the allocation-free UI renderer."""
import argparse
import hashlib
import math
from pathlib import Path
import struct

from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parents[1]
FONT_SHA256 = '29160a80ff49ddcab2c97711247e08b1fab27a484a329ce8b813d820dc559031'
ASCII = ''.join(chr(code) for code in range(32, 127)) + '©'
DIGITS = '0123456789:- '


def coverage(value):
    # Match the renderer's 16 shift-based opacity levels, including both endpoints.
    return min(range(16), key=lambda level: abs((level + (level >> 3)) * 255 - value * 16))


def build(source, characters, size, weight, optical):
    font = ImageFont.truetype(str(source), size)
    font.set_variation_by_axes([optical, weight])
    boxes = {ch: font.getbbox(ch, anchor='ls') for ch in characters}
    top = min(box[1] for box in boxes.values())
    bottom = max(box[3] for box in boxes.values())
    height = bottom - top
    widths = {ch: max(math.ceil(font.getlength(ch)), box[2]) - min(0, box[0])
              for ch, box in boxes.items()}
    if characters == DIGITS:
        width = max(widths[ch] for ch in '0123456789')
        widths.update({ch: width for ch in '0123456789'})
    index, masks = bytearray(), bytearray()
    for ch in characters:
        width = widths[ch]
        stride = (width + 1) // 2
        left = min(0, boxes[ch][0])
        advance = max(math.ceil(font.getlength(ch)), boxes[ch][2]) - left
        image = Image.new('L', (width, height))
        ImageDraw.Draw(image).text((-left + (width - advance) // 2, -top), ch,
                                   font=font, fill=255, anchor='ls')
        rows = []
        for y in range(height):
            row = bytearray(stride)
            for x in range(width):
                row[x // 2] |= coverage(image.getpixel((x, y))) << (4 * (x % 2))
            rows.append(row)
        first = next((y for y, row in enumerate(rows) if any(row)), height)
        end = next((y + 1 for y in range(height - 1, -1, -1) if any(rows[y])), first)
        index.extend(struct.pack('<HBBB', len(masks), width, first, end - first))
        masks.extend(b''.join(rows[first:end]))
    return bytes((height, max(widths.values()))) + index + masks


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('font', type=Path)
    parser.add_argument('--out', type=Path, default=ROOT / 'service/ui/fonts')
    args = parser.parse_args()
    if hashlib.sha256(args.font.read_bytes()).hexdigest() != FONT_SHA256:
        parser.error('font source does not match the pinned Inter SHA-256')
    args.out.mkdir(parents=True, exist_ok=True)
    for filename, chars, size, weight, optical in (
        ('caption.bin', ASCII, 10, 500, 14),
        ('label.bin', ASCII, 17, 500, 14),
        ('value.bin', DIGITS, 27, 500, 20),
        ('digits.bin', DIGITS, 52, 500, 32),
    ):
        data = build(args.font, chars, size, weight, optical)
        (args.out / filename).write_bytes(data)
        print(f'{filename}: {len(data)} bytes, line height {data[0]}, maximum advance {data[1]}')


if __name__ == '__main__':
    main()
