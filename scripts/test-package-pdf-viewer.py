#!/usr/bin/env python3
"""Check the standalone PDF manifest generator using synthetic artifact bytes."""
import hashlib
import importlib.util
import json
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SCRIPT = Path(__file__).with_name('package-pdf-viewer.py')
spec = importlib.util.spec_from_file_location('pdf_packaging', SCRIPT)
packaging = importlib.util.module_from_spec(spec)
spec.loader.exec_module(packaging)

bench_spec = importlib.util.spec_from_file_location('pdf_benchmark', SCRIPT.with_name('bench-pdf-viewer.py'))
benchmark = importlib.util.module_from_spec(bench_spec)
bench_spec.loader.exec_module(benchmark)


class PdfBenchmark(unittest.TestCase):
    def test_worker_rebuilt_during_benchmark_does_not_publish_mislabeled_timings(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            worker = root / 'worker'
            worker.write_bytes(b'old')
            harness = root / 'harness'
            harness.touch()
            report = root / 'report.json'
            report.write_text('previous report')

            def measure(*args, **kwargs):
                worker.write_bytes(b'new')
                return subprocess.CompletedProcess(args, 0,
                    '{"open_us":1,"first_tile_us":2,"warm_tile_p50_us":3,"warm_tile_p95_us":4}', '')

            args = ['bench-pdf-viewer.py', '--harness', str(harness), '--worker', str(worker),
                    '--output', str(report), '--iterations', '1']
            with patch.object(sys, 'argv', args), patch.object(benchmark.subprocess, 'run', side_effect=measure):
                with self.assertRaises(SystemExit) as failure:
                    benchmark.main()
            self.assertNotEqual(failure.exception.code, 0)
            self.assertEqual(report.read_text(), 'previous report')


class PdfPackage(unittest.TestCase):
    @staticmethod
    def elf(machine):
        data = bytearray(64)
        data[:7] = b'\x7fELF\x02\x01\x01'
        struct.pack_into('<HHIQ', data, 16, 3, machine, 1, 0x1000)
        struct.pack_into('<H', data, 52, 64)
        return data

    @staticmethod
    def universal(cpu_types):
        data = bytearray(struct.pack('>II', 0xCAFEBABE, len(cpu_types)))
        offset = 8 + 20 * len(cpu_types)
        for index, cpu in enumerate(cpu_types):
            data.extend(struct.pack('>IIIII', cpu, 0, offset + 32 * index, 32, 0))
        for cpu in cpu_types:
            data.extend(struct.pack('<IIII', 0xFEEDFACF, cpu, 0, 2) + bytes(16))
        return data

    def test_build_passes_cargo_command_arguments_to_build_and_metadata(self):
        with tempfile.TemporaryDirectory() as work:
            output = Path(work) / 'staged'
            cargo = ['cargo wrapper', '+1.99.1', '--offline']

            def build(command, **_):
                self.assertEqual(command[:4], [*cargo, 'build'])
                directory = Path(command[command.index('--target-dir') + 1])
                worker = directory / 'release/hedit-pdf-worker'
                worker.parent.mkdir(parents=True)
                worker.write_bytes(self.elf(62))

            def metadata(command, **_):
                self.assertEqual(command[:4], [*cargo, 'metadata'])
                return json.dumps({'packages': [], 'resolve': {'nodes': []}})

            args = [str(SCRIPT), '--build', '--output', str(output), '--cargo-command', *cargo]
            with patch.object(sys, 'argv', args), patch.object(sys, 'platform', 'linux'), \
                    patch.object(packaging.platform, 'machine', return_value='x86_64'), \
                    patch.object(packaging.subprocess, 'run', side_effect=build), \
                    patch.object(packaging.subprocess, 'check_output', side_effect=metadata), \
                    patch.object(packaging, 'write_build_report', side_effect=packaging.metadata):
                packaging.main()
            self.assertTrue((output / 'pdf-viewer.json').is_file())

    def test_exact_binary_descriptor_and_target_aliases(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            worker = root / 'hedit-pdf-worker'
            payload = self.elf(62)
            worker.write_bytes(payload)
            output = root / 'output'
            command = [sys.executable, str(SCRIPT), '--output', str(output)]
            target = f'linux-x86_64={worker}'
            subprocess.run(command + ['--artifact', target], check=True)
            manifest = json.loads((output / 'pdf-viewer.json').read_text())
            self.assertEqual(manifest['api_version'], 6)
            self.assertEqual(manifest['viewer']['artifacts'], {'linux-x86_64': {
                'file_name': worker.name, 'sha256': hashlib.sha256(payload).hexdigest(),
                'size_bytes': len(payload),
            }})
            for params in (['--artifact', target, '--artifact', target],
                           ['--artifact', f'windows-x86_64={worker}'],
                           ['--artifact', f'linux-aarch64={worker}']):
                self.assertNotEqual(subprocess.run(command + params, capture_output=True).returncode, 0)

    def test_universal_requires_both_slices_and_rejection_preserves_manifest(self):
        with tempfile.TemporaryDirectory() as work:
            directory = Path(work)
            worker = directory / 'hedit-pdf-worker'
            output = directory / 'output'
            command = [sys.executable, str(SCRIPT), '--output', str(output),
                       '--artifact', f'macos-universal={worker}']
            worker.write_bytes(self.universal((0x01000007, 0x0100000C)))
            subprocess.run(command, check=True)
            manifest = output / 'pdf-viewer.json'
            before = manifest.read_bytes()
            worker.write_bytes(self.universal((0x01000007, 0x01000007)))
            self.assertNotEqual(subprocess.run(command, capture_output=True).returncode, 0)
            self.assertEqual(manifest.read_bytes(), before)

    def test_windows_descriptor_requires_the_x86_64_pe32_plus_executable(self):
        with tempfile.TemporaryDirectory() as work:
            directory = Path(work)
            worker = directory / 'hedit-pdf-worker.exe'
            output = directory / 'output'
            command = [sys.executable, str(SCRIPT), '--output', str(output),
                       '--artifact', f'windows-x86_64={worker}']
            header = bytearray(256)
            header[:2] = b'MZ'
            struct.pack_into('<I', header, 60, 64)
            struct.pack_into('<4sHHIIIHHH', header, 64,
                             b'PE\x00\x00', 0x8664, 1, 0, 0, 0, 112, 2, 0x20B)
            worker.write_bytes(header)
            subprocess.run(command, check=True)
            struct.pack_into('<H', header, 68, 0xAA64)
            worker.write_bytes(header)
            self.assertNotEqual(subprocess.run(command, capture_output=True).returncode, 0)

    def test_universal_inventory_includes_dependencies_from_both_platforms(self):
        with tempfile.TemporaryDirectory() as work:
            output = Path(work)

            def graph(command, **_):
                platform = command[-1]
                names = ('worker', platform)
                return json.dumps({
                    'packages': [
                        {'name': name, 'id': name, 'version': '1.0.0', 'source': None,
                         'license': None, 'license_file': None,
                         'manifest_path': str(output / name / 'Cargo.toml')}
                        for name in names
                    ],
                    'resolve': {'nodes': [
                        {'id': 'worker', 'dependencies': [platform]},
                        {'id': platform, 'dependencies': []},
                    ]},
                })

            with patch.object(packaging.subprocess, 'check_output', side_effect=graph):
                packaging.metadata('macos-universal', output)
            sbom = json.loads((output / 'worker.cdx.json').read_text())
            edges = {item['ref']: item['dependsOn'] for item in sbom['dependencies']}
            self.assertEqual(edges['pkg:cargo/worker@1.0.0'], [
                'pkg:cargo/aarch64-apple-darwin@1.0.0', 'pkg:cargo/x86_64-apple-darwin@1.0.0',
            ])

    def test_in_place_worker_is_verified_after_collecting_notices(self):
        with tempfile.TemporaryDirectory() as work:
            output = Path(work)
            worker = output / 'hedit-pdf-worker'
            worker.write_bytes(self.elf(62))
            worker.chmod(0o755)
            manifest = output / 'pdf-viewer.json'
            manifest.write_bytes(b'previous manifest')
            arguments = [str(SCRIPT), '--output', work, '--artifact', f'linux-x86_64={worker}',
                         '--license-target', 'linux-x86_64']

            def rebuild_worker(*_):
                worker.write_bytes(self.elf(62) + b'rebuilt worker')

            with patch.object(sys, 'argv', arguments), \
                    patch.object(packaging, 'write_build_report', side_effect=rebuild_worker):
                with self.assertRaisesRegex(ValueError, 'changed during staging'):
                    packaging.main()
            self.assertEqual(manifest.read_bytes(), b'previous manifest')
            self.assertFalse((output / 'SHA256SUMS').exists())

    @unittest.skipUnless(packaging.os.name == 'posix', 'Unix executable permissions')
    def test_in_place_worker_requires_executable_permissions(self):
        with tempfile.TemporaryDirectory() as work:
            worker = Path(work) / 'hedit-pdf-worker'
            worker.write_bytes(self.elf(62))
            worker.chmod(0o600)
            arguments = [str(SCRIPT), '--output', work, '--artifact', f'linux-x86_64={worker}',
                         '--license-target', 'linux-x86_64']
            with patch.object(sys, 'argv', arguments), patch.object(packaging, 'write_build_report'):
                with self.assertRaisesRegex(ValueError, 'executable bit'):
                    packaging.main()
            self.assertFalse((Path(work) / 'pdf-viewer.json').exists())

    @unittest.skipUnless(sys.platform != 'win32', 'creating symbolic links may require elevation')
    def test_manifest_staging_does_not_follow_an_existing_link(self):
        with tempfile.TemporaryDirectory() as work:
            directory = Path(work)
            worker = directory / 'hedit-pdf-worker'
            worker.write_bytes(self.elf(62))
            output = directory / 'output'
            output.mkdir()
            original = directory / 'keep'
            original.write_bytes(b'preserve this file')
            manifest = output / 'pdf-viewer.json'
            manifest.symlink_to(original)
            subprocess.run([sys.executable, str(SCRIPT), '--output', str(output),
                            '--artifact', f'linux-x86_64={worker}'], check=True)
            self.assertFalse(manifest.is_symlink())
            self.assertEqual(original.read_bytes(), b'preserve this file')


if __name__ == '__main__':
    unittest.main()
