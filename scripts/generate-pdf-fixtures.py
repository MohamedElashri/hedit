"""Generate public-domain PDF geometry, scan and long-document probe inputs."""
from pathlib import Path
import argparse
import zlib


def stream(data, attributes=b""):
    return (b"<< /Length %d " % len(data) + attributes + b" >>\nstream\n"
            + data + b"\nendstream")


def pdf(path, objects):
    output = bytearray(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")
    offsets = []
    for number, body in enumerate(objects, 1):
        offsets.append(len(output))
        output.extend(b"%d 0 obj\n" % number + body + b"\nendobj\n")
    start = len(output)
    output.extend(b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1))
    for offset in offsets:
        output.extend(b"%010d 00000 n \n" % offset)
    output.extend(b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n"
                  % (len(objects) + 1, start))
    path.write_bytes(output)


def pages(count, body_ref, rotate=False, resources=b"<< >>"):
    kids = b" ".join(b"%d 0 R" % (index + 3) for index in range(count))
    return [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Count %d /Kids [" % count + kids + b"] >>",
        *[
            (b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 720 580] "
             b"/CropBox [17 23 657 523] /Rotate %d /Contents %d 0 R /Resources "
             % ((index % 4) * 90 if rotate else 0, body_ref)) + resources + b" >>"
            for index in range(count)
        ],
    ]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    directory = parser.parse_args().out
    directory.mkdir(parents=True, exist_ok=True)
    colors = b"""q
1 0 0 rg 70 70 80 50 re f
0 1 0 rg 460 130 60 100 re f
0 0 1 rg 160 365 95 60 re f
0 0 0 RG 3 w 40 310 m 640 30 l S
BT /F1 14 Tf 100 280 Td (Hedit generated PDF fixture) Tj ET
Q
"""
    font = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"
    for filename, count in (("geometry.pdf", 4), ("long.pdf", 256)):
        resource = b"<< /Font << /F1 %d 0 R >> >>" % (count + 4)
        pdf(directory / filename, pages(count, count + 3, True, resource)
            + [stream(colors), font])
    width, height = 4800, 6400
    compressor = zlib.compressobj(level=6)
    tile = (b"\x31\xc0\xfe" * 24 + b"\x81\x20\x80" * 24) * (width // 48)
    image = bytearray()
    for _ in range(height):
        image.extend(compressor.compress(tile))
    image.extend(compressor.flush())
    props = (b"/Type /XObject /Subtype /Image /ColorSpace /DeviceRGB "
             b"/BitsPerComponent 8 /Width %d /Height %d /Filter /FlateDecode"
             % (width, height))
    pdf(directory / "scan.pdf",
        pages(1, 4, resources=b"<< /XObject << /Im1 5 0 R >> >>")
        + [stream(b"q 640 0 0 500 17 23 cm /Im1 Do Q\n"), stream(image, props)])


if __name__ == "__main__":
    main()
