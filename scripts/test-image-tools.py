#!/usr/bin/env python3
import struct
import subprocess
import sys
import tempfile
import unittest
import zlib
from pathlib import Path


class PpmToPng(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.source = Path(work.name) / 'source.ppm'
        self.output = Path(work.name) / 'output.png'

    def convert(self, ppm):
        self.source.write_bytes(ppm)
        return subprocess.run([sys.executable, Path(__file__).with_name('ppm-to-png.py'),
                               self.source, self.output], capture_output=True, timeout=2)

    def assert_rejected(self, ppm):
        result = self.convert(ppm)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(self.output.exists())

    def test_truncated_header_exits_instead_of_hanging(self):
        self.assert_rejected(b'P6\n1')

    def test_truncated_raster_is_rejected_before_writing_png(self):
        self.assert_rejected(b'P6\n2 1\n255\n\xff\x00\x00')

    def test_zero_dimension_is_rejected_before_writing_png(self):
        self.assert_rejected(b'P6\n0 1\n255\n')

    def test_header_comments_are_allowed_and_binary_pixels_are_preserved(self):
        result = self.convert(b'P6\n# example\n1 1\n255\n\x20#\xff')
        self.assertEqual(result.returncode, 0, result.stderr)
        png = self.output.read_bytes()
        self.assertEqual(png[37:41], b'IDAT')
        length = struct.unpack_from('>I', png, 33)[0]
        self.assertEqual(zlib.decompress(png[41:41 + length]), b'\x00\x20#\xff')

    def test_binary_ppm_with_lower_maximum_sample_is_scaled_to_png_channels(self):
        result = self.convert(b'P6\n1 1\n100\n\x002d')
        self.assertEqual(result.returncode, 0, result.stderr)
        png = self.output.read_bytes()
        length = struct.unpack_from('>I', png, 33)[0]
        self.assertEqual(zlib.decompress(png[41:41 + length]), b'\x00\x00\x80\xff')


if __name__ == '__main__':
    unittest.main()
