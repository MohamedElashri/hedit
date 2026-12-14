#!/usr/bin/env python3
"""Validate a release tag and optionally export its dated changelog entry."""
import argparse
from datetime import date
import os
from pathlib import Path
import re
import sys
import tomllib

from docs_links import markdown_lines

ROOT = Path(__file__).resolve().parents[1]


def release_notes(changelog, version):
    pattern = re.compile(rf'## \[{re.escape(version)}\] - (\d{{4}}-\d{{2}}-\d{{2}})[ \t]*')
    lines = list(markdown_lines(changelog))
    headings = [(i, line.rstrip('\r\n')) for i, (line, fenced) in enumerate(lines)
                if not fenced and line.startswith('## ')]
    entries = [(i, match) for i, header in headings if (match := pattern.fullmatch(header))]
    if len(entries) != 1:
        raise ValueError(f'CHANGELOG.md must have exactly one dated [{version}] entry.')
    start, entry = entries[0]
    date.fromisoformat(entry.group(1))
    end = next((i for i, _ in headings if i > start), len(lines))
    selected = lines[start + 1:end]
    if not any(not fenced and re.match(r'^-\s+\S', line) for line, fenced in selected):
        raise ValueError(f'CHANGELOG.md [{version}] has no release notes.')
    return ''.join(line for line, _ in selected).strip() + '\n'


def release_version():
    metadata = tomllib.loads((ROOT / 'Cargo.toml').read_text(encoding='utf-8'))
    workspace = metadata.get('workspace', {})

    def version(package):
        value = package['version']
        if isinstance(value, dict) and value.get('workspace') is True:
            return workspace['package']['version']
        return value

    expected = version(metadata['package'])
    for member in workspace.get('members', []):
        manifest = ROOT / member / 'Cargo.toml'
        package = tomllib.loads(manifest.read_text(encoding='utf-8'))['package']
        actual = version(package)
        if actual != expected:
            raise ValueError(f'{manifest.relative_to(ROOT).as_posix()} version {actual!r} '
                             f'must match the editor version {expected!r}.')
    return expected


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    output = parser.add_mutually_exclusive_group()
    output.add_argument('--notes-file', type=Path,
                        help='Write this release\'s changelog entry to a UTF-8 file.')
    output.add_argument('--version-only', action='store_true',
                        help='Check the tag and workspace versions without reading the changelog.')
    args = parser.parse_args(argv)
    try:
        version = release_version()
    except ValueError as error:
        sys.exit(str(error))
    expected = f'v{version}'
    tag = os.environ.get('RELEASE_TAG', '')
    if not tag:
        sys.exit('Set RELEASE_TAG, for example: make release-check RELEASE_TAG=' + expected)
    if tag != expected:
        sys.exit(f'Release tag {tag!r} must match Cargo.toml: {expected}')
    if args.version_only:
        print(f'Release tag matches workspace package versions: {tag}')
        return
    try:
        notes = release_notes((ROOT / 'CHANGELOG.md').read_text(encoding='utf-8'), version)
    except ValueError as error:
        sys.exit(str(error))
    if args.notes_file:
        args.notes_file.write_text(notes, encoding='utf-8')
    print(f'Release tag and changelog match package version: {tag}')


if __name__ == '__main__':
    main()
