#!/usr/bin/env python3
"""Package an x86-64 Windows executable as a portable ZIP with a checksum."""
import argparse
from contextlib import contextmanager
import hashlib
import os
import json
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import tomllib
import zipfile
from package_resources import copy_documentation

ROOT = Path(__file__).resolve().parents[1]


def version():
    return tomllib.loads((ROOT / 'Cargo.toml').read_text(encoding='utf-8'))['package']['version']


def check_binary(binary):
    """Reject a missing executable, a Unix binary, or the wrong PE architecture."""
    with binary.open('rb') as source:
        header = source.read(64)
        if len(header) != 64 or header[:2] != b'MZ':
            raise ValueError('Expected a Windows PE executable; build with the MSVC toolchain.')
        source.seek(struct.unpack_from('<I', header, 60)[0])
        pe = source.read(6)
        if pe != b'PE\0\0\x64\x86':
            raise ValueError('Expected an x86-64 Windows PE executable.')


def package(binary, out_dir, worker=None, json_tool=None):
    check_binary(binary)
    worker = worker or binary.with_name('hedit-plugin-worker.exe')
    check_binary(worker)
    json_tool = json_tool or binary.with_name('hedit-json-tools.exe')
    check_binary(json_tool)
    name = f'hedit-{version()}-windows-x86_64'
    out_dir.mkdir(parents=True, exist_ok=True)
    archive = out_dir / f'{name}.zip'
    with tempfile.TemporaryDirectory(prefix='.hedit-windows-', dir=out_dir) as work:
        stage = Path(work) / name
        stage.mkdir()
        shutil.copy2(binary, stage / 'hedit.exe')
        shutil.copy2(worker, stage / 'hedit-plugin-worker.exe')
        shutil.copy2(json_tool, stage / 'hedit-json-tools.exe')
        copy_documentation(ROOT, stage)
        shutil.copytree(ROOT / 'themes', stage / 'themes')
        shutil.copytree(ROOT / 'examples/cuda', stage / 'examples/cuda')
        temporary = Path(work) / archive.name
        with zipfile.ZipFile(temporary, 'w', compression=zipfile.ZIP_DEFLATED) as output:
            for path in sorted(stage.rglob('*')):
                if path.is_file():
                    output.write(path, path.relative_to(stage.parent).as_posix())
        temporary.replace(archive)
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    archive.with_name(archive.name + '.sha256').write_text(
        f'{digest}  {archive.name}\n', encoding='utf-8', newline='\n')
    return archive


@contextmanager
def smoke_directory():
    # Spaces in the installation path catch common Windows launch mistakes.
    directory = tempfile.TemporaryDirectory(prefix='hedit portable test ')
    try:
        yield Path(directory.name)
    finally:
        probe_error = sys.exception()
        try:
            for attempt in range(6):
                try:
                    directory.cleanup()
                    break
                except OSError as error:
                    # Windows can briefly retain a handle to an extracted executable.
                    if getattr(error, 'winerror', None) not in (32, 33) or attempt == 5:
                        raise
                    time.sleep(0.25 * (attempt + 1))
        except OSError as error:
            if probe_error is None:
                raise
            probe_error.add_note(f'Could not remove the smoke test directory: {error}')


def smoke(archive, native_broker=False):
    digest, filename = archive.with_name(archive.name + '.sha256').read_text(encoding='utf-8').strip().split('  ')
    if filename != archive.name or digest != hashlib.sha256(archive.read_bytes()).hexdigest():
        raise ValueError('Archive checksum does not match.')
    with smoke_directory() as work:
        with zipfile.ZipFile(archive) as bundle:
            bundle.extractall(work)
        root = work / archive.stem
        for relative in ['hedit.exe', 'hedit-plugin-worker.exe', 'hedit-json-tools.exe', 'LICENSE', 'USER_GUIDE.md',
                         'themes/hedit-ink.json', 'assets/dictionaries/en_US-LICENSE.txt',
                         'examples/cuda/vector_add.cu', 'docs/extensions.md',
                         'examples/extensions/markdown-task.json',
                         'examples/extensions/markdown-quote.json']:
            if not (root / relative).is_file():
                raise ValueError(f'Missing package resource: {relative}')
        binary = root / 'hedit.exe'
        output = subprocess.run([str(binary), '--version'], check=True, capture_output=True, timeout=30)
        if output.stdout.decode('utf-8').strip() != f'hedit {version()}':
            raise ValueError('Packaged executable version does not match Cargo.toml.')
        worker = root / 'hedit-plugin-worker.exe'
        output = subprocess.run([str(worker), '--version'], check=True, capture_output=True, timeout=30)
        if output.stdout.decode('utf-8').strip() != f'hedit-plugin-worker {version()}':
            raise ValueError('Packaged Lua worker version does not match Cargo.toml.')
        json_tool = root / 'hedit-json-tools.exe'
        output = subprocess.run([str(json_tool), '--version'], check=True, capture_output=True, timeout=30)
        if output.stdout.decode('utf-8').strip() != f'hedit-json-tools {version()}':
            raise ValueError('Packaged JSON reference version does not match Cargo.toml.')
        output = subprocess.run([str(binary), '--help'], check=True, capture_output=True, timeout=30)
        if b'Usage: hedit' not in output.stdout:
            raise ValueError('Packaged executable did not print its help.')
        fixture = work / 'lua-fixture.json'
        fixture.write_text(json.dumps([{
            'command': 'markdown-quote.quote',
            'input': 'café / 東京', 'expected': '> café / 東京',
        }]), encoding='utf-8')
        subprocess.run([str(binary), 'plugin', 'test',
                        str(root / 'examples/extensions/markdown-quote.json'), str(fixture)],
                       check=True, capture_output=True, timeout=30)
        for name in ['sdk-markdown', 'sdk-table', 'sdk-trim', 'scoped-json', 'scoped-rename', 'scoped-markdown-html']:
            subprocess.run([str(binary), 'plugin', 'test',
                            str(root / f'examples/extensions/{name}.json'),
                            str(root / f'examples/extensions/{name}.fixtures.json')],
                           check=True, capture_output=True, timeout=30)
        if native_broker:
            environment = dict(os.environ, HEDIT_REFERENCE_TOOL=str(json_tool))
            subprocess.run(['cargo', 'test', '--locked', '-p', 'hedit-json-tools',
                            '--test', 'native_reference'], cwd=ROOT, env=environment, check=True)



def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=ROOT / 'target/release/hedit.exe')
    parser.add_argument('--worker', type=Path, help='Headless Lua worker (defaults beside the editor).')
    parser.add_argument('--out-dir', type=Path, default=ROOT / 'dist')
    parser.add_argument('--smoke', action='store_true', help='Extract and run the package (requires Windows).')
    parser.add_argument('--native-broker', action='store_true', help='Exercise the extracted native image through the workspace broker fixture.')
    args = parser.parse_args()
    try:
        archive = package(args.binary, args.out_dir, args.worker)
        if args.smoke:
            smoke(archive, args.native_broker)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        if isinstance(error, subprocess.CalledProcessError):
            for output in (error.stdout, error.stderr):
                if output:
                    print(output.decode('utf-8', errors='replace').rstrip(), file=sys.stderr)
        for note in getattr(error, '__notes__', ()):
            print(note, file=sys.stderr)
        parser.exit(1, f'{error}\n')
    print(archive)
    print(archive.with_name(archive.name + '.sha256'))


if __name__ == '__main__':
    main()
