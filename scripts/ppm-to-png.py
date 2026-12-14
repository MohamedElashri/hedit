#!/usr/bin/env python3
"""Convert a binary PPM (P6) image to PNG with the standard library only.

Usage: python3 scripts/ppm-to-png.py input.ppm output.png
"""
import struct
import sys
import zlib
from pathlib import Path


def read_ppm(path):
    data = Path(path).read_bytes()
    if not data.startswith(b'P6') or not data[2:3].isspace():
        raise ValueError('Expected an 8-bit binary PPM (P6).')
    fields, index = [], 2
    while len(fields) < 3:
        while index < len(data):
            if data[index:index + 1].isspace():
                index += 1
            elif data[index] == ord('#'):
                index += 1
                while index < len(data) and data[index] not in b'\r\n':
                    index += 1
            else:
                break
        start = index
        while index < len(data) and data[index:index + 1].isdigit():
            index += 1
        if index == start or index == len(data):
            raise ValueError('Invalid or incomplete PPM header.')
        fields.append(int(data[start:index]))
    width, height, maxval = fields
    if not 0 < maxval <= 255 or not data[index:index + 1].isspace():
        raise ValueError('Expected a PPM image with a maximum sample value between 1 and 255.')
    if not 0 < width < 2**31 or not 0 < height < 2**31:
        raise ValueError('PPM dimensions are outside the PNG limits.')
    raster = index + 1
    size = width * height * 3
    if len(data) - raster < size:
        raise ValueError('Incomplete PPM raster.')
    pixels = data[raster:raster + size]
    if maxval < 255:
        if max(pixels) > maxval:
            raise ValueError('PPM raster contains a sample greater than its maximum.')
        table = bytes((value * 255 + maxval // 2) // maxval for value in range(maxval + 1))
        pixels = pixels.translate(table.ljust(256, b'\0'))
    return width, height, pixels


def write_png(path, width, height, pixels):
    def chunk(kind, body):
        return (struct.pack('>I', len(body)) + kind + body
                + struct.pack('>I', zlib.crc32(kind + body) & 0xFFFFFFFF))
    stride = width * 3
    rows = b''.join(b'\x00' + pixels[y * stride:(y + 1) * stride] for y in range(height))
    with open(path, 'wb') as out:
        out.write(b'\x89PNG\r\n\x1a\n')
        out.write(chunk(b'IHDR', struct.pack('>IIBBBBB', width, height, 8, 2, 0, 0, 0)))
        out.write(chunk(b'IDAT', zlib.compress(rows, 9)))
        out.write(chunk(b'IEND', b''))


if __name__ == '__main__':
    if len(sys.argv) != 3:
        sys.exit(__doc__.strip())
    try:
        write_png(sys.argv[2], *read_ppm(sys.argv[1]))
    except (OSError, ValueError) as error:
        sys.exit(str(error))
