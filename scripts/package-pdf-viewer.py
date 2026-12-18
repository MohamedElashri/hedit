#!/usr/bin/env python3
"""Describe final signed worker bytes and collect per-target build and license evidence."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import stat
import struct
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
WORKER = ROOT / 'extensions/pdf'
TARGETS = {
    'linux-x86_64': ('x86_64-unknown-linux-gnu',),
    'linux-aarch64': ('aarch64-unknown-linux-gnu',),
    'macos-universal': ('aarch64-apple-darwin', 'x86_64-apple-darwin'),
    'windows-x86_64': ('x86_64-pc-windows-msvc',),
}
MAX_BINARY = 64 * 1024 * 1024


def digest(path):
    with path.open('rb') as file:
        return hashlib.file_digest(file, 'sha256').hexdigest()


def descriptor(artifacts):
    catalog = json.loads((ROOT / 'extensions/catalog.json').read_text(encoding='utf-8'))
    pdf = next(extension for extension in catalog if extension['id'] == 'hedit.pdf')
    return {
        'api_version': 6,
        'id': pdf['id'],
        'viewer': {
            'id': 'pdf',
            'title': pdf['title'],
            'extensions': ['pdf'],
            'media_type': 'application/pdf',
            'presentation': 'paged_raster_v1',
            'protocol_version': 1,
            'permissions': ['viewer.document.read', 'viewer.render'],
            'artifacts': artifacts,
        },
    }


def check_target(target, source, size):
    """Classify a bounded set of native executable headers without running the image."""
    header = source.read(64)
    if target.startswith('linux-'):
        machine = 62 if target == 'linux-x86_64' else 183
        valid = (
            len(header) == 64 and header.startswith(b'\x7fELF\x02\x01\x01')
            and struct.unpack_from('<H', header, 16)[0] in (2, 3)
            and struct.unpack_from('<H', header, 18)[0] == machine
            and struct.unpack_from('<I', header, 20)[0] == 1
            and struct.unpack_from('<Q', header, 24)[0] != 0
            and struct.unpack_from('<H', header, 52)[0] == 64
        )
    elif target == 'windows-x86_64':
        valid = False
        if len(header) == 64 and header.startswith(b'MZ'):
            offset = struct.unpack_from('<I', header, 60)[0]
            if 64 <= offset <= min(size - 136, 1024 * 1024):
                source.seek(offset)
                pe = source.read(26)
                valid = (len(pe) == 26 and pe.startswith(b'PE\x00\x00\x64\x86')
                         and struct.unpack_from('<H', pe, 20)[0] >= 112
                         and struct.unpack_from('<H', pe, 22)[0] & 0x2002 == 2
                         and struct.unpack_from('<H', pe, 24)[0] == 0x20B)
    else:
        valid = is_universal_macos(source, header, size)
    if not valid:
        raise ValueError(f'The worker is not an executable for {target}.')


def is_universal_macos(source, header, size):
    fat = {b'\xca\xfe\xba\xbe': '>IIIII', b'\xca\xfe\xba\xbf': '>IIQQII'}
    layout = fat.get(header[:4])
    if layout is None or len(header) < 8:
        return False
    count = struct.unpack_from('>I', header, 4)[0]
    if not 2 <= count <= 16:
        return False
    length = count * struct.calcsize(layout)
    source.seek(8)
    table = source.read(length)
    if len(table) != length:
        return False
    expected = {0x01000007, 0x0100000C}
    seen = set()
    ranges = []
    for cpu, subtype, offset, length, align, *_ in struct.iter_unpack(layout, table):
        end = offset + length
        if (cpu not in expected or (cpu, subtype) in seen or offset < 8 + len(table)
                or length < 32 or end > size or align > 31 or offset % (1 << align)
                or any(offset < stop and start < end for start, stop in ranges)):
            return False
        source.seek(offset)
        if source.read(16) != struct.pack('<IIII', 0xFEEDFACF, cpu, subtype, 2):
            return False
        seen.add((cpu, subtype))
        ranges.append((offset, end))
    return {cpu for cpu, _ in seen} == expected


def file_identity(info):
    # Windows Python 3.12 reports creation time for lstat's ctime and
    # metadata change time for fstat's ctime. Both report the creation time.
    timestamp = info.st_ctime_ns
    if os.name == 'nt':
        timestamp = getattr(info, 'st_birthtime_ns', timestamp)
    return info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, timestamp


def describe_binary(target, path, copy_to=None):
    expected = 'hedit-pdf-worker.exe' if target == 'windows-x86_64' else 'hedit-pdf-worker'
    before = path.lstat()
    if path.name != expected or not stat.S_ISREG(before.st_mode):
        raise ValueError(f'Provide a regular {expected} for {target}.')
    if not 0 < before.st_size <= MAX_BINARY:
        raise ValueError(f'{path} exceeds the worker artifact size limit or is empty.')
    changed = f'{path} changed while computing its digest.'
    checksum = hashlib.sha256()
    flags = (os.O_RDONLY | getattr(os, 'O_NONBLOCK', 0)
             | getattr(os, 'O_NOFOLLOW', 0) | getattr(os, 'O_BINARY', 0))
    with os.fdopen(os.open(path, flags), 'rb') as binary:
        opened = os.fstat(binary.fileno())
        if not stat.S_ISREG(opened.st_mode) or file_identity(opened) != file_identity(before):
            raise ValueError(changed)
        check_target(target, binary, before.st_size)
        binary.seek(0)
        remaining = before.st_size
        while remaining:
            data = binary.read(min(remaining, 1024 * 1024))
            if not data:
                raise ValueError(changed)
            checksum.update(data)
            if copy_to is not None:
                copy_to.write(data)
            remaining -= len(data)
        extra_data = binary.read(1)
        after = os.fstat(binary.fileno())
        if (extra_data or after.st_ctime_ns != opened.st_ctime_ns
                or file_identity(after) != file_identity(before)
                or file_identity(path.lstat()) != file_identity(before)):
            raise ValueError(changed)
    return {'file_name': expected, 'sha256': checksum.hexdigest(), 'size_bytes': before.st_size}


def write_text(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    encoded = value.encode('utf-8')
    if (not path.is_symlink() and path.is_file() and path.stat().st_size == len(encoded)
            and path.read_bytes() == encoded):
        return
    with tempfile.TemporaryDirectory(dir=path.parent) as work:
        temporary = Path(work) / path.name
        temporary.write_bytes(encoded)
        temporary.replace(path)


def write_json(path, value):
    write_text(path, json.dumps(value, indent=2, sort_keys=True) + '\n')


def metadata(target, output, cargo=('cargo',)):
    command = [*cargo, 'metadata', '--locked', '--offline', '--format-version', '1',
               '--manifest-path', str(WORKER / 'Cargo.toml'), '--filter-platform']
    locked_packages = {}
    dependencies = {}
    for platform in TARGETS[target]:
        graph = json.loads(subprocess.check_output(command + [platform], cwd=ROOT))
        locked_packages.update((item['id'], item) for item in graph['packages'])
        for node in graph['resolve']['nodes']:
            dependencies.setdefault(node['id'], set()).update(node['dependencies'])
    packages = []
    refs = {}
    for item in sorted(locked_packages.values(), key=lambda package: (package['name'], package['version'])):
        name, version = item['name'], item['version']
        refs[item['id']] = f'pkg:cargo/{name}@{version}'
        root = Path(item['manifest_path']).parent
        paths = [file for file in root.glob('*') if file.name.upper().startswith(('LICENSE', 'COPYING', 'NOTICE'))]
        if item['license_file']:
            paths.append(root / item['license_file'])
        for folder in ('assets', 'data'):
            paths.extend(file for file in (root / folder).rglob('*')
                         if file.name.upper().startswith(('LICENSE', 'COPYING', 'NOTICE', 'CGATS_LICENSE')))
        component = {'name': name, 'version': version, 'license': item['license'],
                     'source': item['source'], 'purl': refs[item['id']], 'notices': []}
        for notice in sorted(set(paths)):
            if notice.is_file():
                relative = Path('licenses') / f'{name}-{version}' / notice.relative_to(root)
                destination = output / relative
                destination.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(notice, destination)
                component['notices'].append(relative.as_posix())
        packages.append(component)
    edges = [{'ref': refs[item], 'dependsOn': sorted(refs[dep] for dep in deps)}
             for item, deps in dependencies.items()]
    components = [{'type': 'library', 'name': p['name'], 'version': p['version'],
                   'bom-ref': p['purl'], 'purl': p['purl'],
                   **({'licenses': [{'expression': p['license']}]} if p['license'] else {})}
                  for p in packages]
    write_json(output / 'worker.cdx.json', {
        'bomFormat': 'CycloneDX', 'specVersion': '1.6', 'version': 1,
        'components': components, 'dependencies': sorted(edges, key=lambda edge: edge['ref']),
    })
    return packages


def build_worker(output, cargo):
    host = (sys.platform, platform.machine().lower())
    target = {
        ('linux', 'x86_64'): 'linux-x86_64',
        ('linux', 'aarch64'): 'linux-aarch64',
        ('darwin', 'arm64'): 'macos-universal',
        ('darwin', 'x86_64'): 'macos-universal',
        ('win32', 'amd64'): 'windows-x86_64',
    }.get(host)
    if target is None:
        raise ValueError(f'There is no bundled PDF worker for {host[0]} {host[1]}.')
    binary = 'hedit-pdf-worker.exe' if target == 'windows-x86_64' else 'hedit-pdf-worker'
    build_dir = output.parent / 'pdf-worker-build'
    command = [*cargo, 'build', '--locked', '--release', '--manifest-path', str(WORKER / 'Cargo.toml'),
               '--target-dir', str(build_dir)]
    if target == 'macos-universal':
        slices = []
        for triple in TARGETS[target]:
            subprocess.run(command + ['--target', triple], check=True, cwd=ROOT)
            slices.append(build_dir / triple / 'release' / binary)
        path = build_dir / binary
        subprocess.run(['lipo', '-create', *slices, '-output', path], check=True)
        subprocess.run(['codesign', '--force', '--sign', '-', path], check=True)
    else:
        subprocess.run(command, check=True, cwd=ROOT)
        path = build_dir / 'release' / binary
    return target, path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument('--artifact', action='append', metavar='TARGET=PATH')
    source.add_argument('--build', action='store_true', help='Build and stage the worker for the current host.')
    cargo_options = parser.add_mutually_exclusive_group()
    cargo_options.add_argument('--cargo', default='cargo', help='Cargo executable for building and collecting licenses.')
    cargo_options.add_argument('--cargo-command', nargs=argparse.REMAINDER,
                               help='Cargo command and arguments. Put this option last.')
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--license-target', choices=TARGETS, help='Collect the locked dependency graph and notices on the build host.')
    args = parser.parse_args()
    cargo = args.cargo_command if args.cargo_command is not None else [args.cargo]
    if not cargo:
        parser.error('--cargo-command requires a Cargo executable.')
    if args.build:
        if args.license_target:
            parser.error('--build selects the license target from the build host.')
        args.license_target, binary = build_worker(args.output.resolve(), cargo)
        args.artifact = [f'{args.license_target}={binary}']
    artifacts = {}
    paths = {}
    for value in args.artifact:
        target, separator, path = value.partition('=')
        if not separator or target not in TARGETS or target in artifacts:
            parser.error(f'Invalid or repeated artifact target: {value}')
        paths[target] = Path(path)
        artifacts[target] = describe_binary(target, paths[target])
    if args.license_target and args.license_target not in artifacts:
        parser.error('The license target must have a matching artifact.')
    if args.license_target:
        artifact = artifacts[args.license_target]
        source = paths[args.license_target]
        destination = args.output / artifact['file_name']
        args.output.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=args.output) as work:
            temporary = Path(work) / destination.name
            copying = source.resolve() != destination.resolve() or destination.is_symlink()
            if copying and args.build:
                # Keep the embedded inputs stable across repeated editor builds.
                try:
                    executable = os.name != 'posix' or bool(destination.stat().st_mode & stat.S_IXUSR)
                    copying = not executable or describe_binary(args.license_target, destination) != artifact
                except (OSError, ValueError):
                    pass
            if copying:
                with temporary.open('xb') as copy_to:
                    if describe_binary(args.license_target, source, copy_to) != artifact:
                        raise ValueError(f'{source} changed during staging.')
                temporary.chmod(0o755)
            write_build_report(args.license_target, args.output, cargo)
            if copying:
                temporary.replace(destination)
            elif describe_binary(args.license_target, destination) != artifact:
                raise ValueError(f'{source} changed during staging.')
            elif (os.name == 'posix' and args.license_target != 'windows-x86_64'
                  and not (destination.stat().st_mode & stat.S_IXUSR)):
                raise ValueError(f'The worker at {destination} must have its executable bit set.')
        write_text(args.output / 'SHA256SUMS', f"{artifact['sha256']}  {artifact['file_name']}\n")
    write_json(args.output / 'pdf-viewer.json', descriptor(artifacts))


def write_build_report(target, output, cargo=('cargo',)):
    packages = metadata(target, output, cargo)
    write_json(output / 'worker-build.json', {
        'target': target,
        'lock_sha256': digest(WORKER / 'Cargo.lock'),
        'source_commit': subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip(),
        'source_dirty': bool(subprocess.check_output(['git', 'status', '--porcelain'], cwd=ROOT)),
        'rustc': subprocess.check_output(['rustc', '-vV'], text=True).strip(),
        'rustflags_sha256': hashlib.sha256(os.environ.get('RUSTFLAGS', '').encode()).hexdigest(),
        'macos_deployment_target': os.environ.get('MACOSX_DEPLOYMENT_TARGET'),
        'components': packages,
    })


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
