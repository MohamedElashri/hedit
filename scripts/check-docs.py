#!/usr/bin/env python3
"""Check links and section anchors in hedit's documentation entry points."""
from html.parser import HTMLParser
from pathlib import Path
import re
import sys
from urllib.parse import unquote, urlsplit

from docs_links import PROSE_LINK, markdown_lines, srcset_candidates

ROOT = Path(__file__).resolve().parents[1]
files = [ROOT / name for name in ['README.md', 'USER_GUIDE.md', 'DEVELOPER_GUIDE.md', 'CHANGELOG.md',
                                   'docs/extensions.md', 'docs/extension-security.md', 'docs/plugin-sdk.md',
                                   'docs/plugin-services.md', 'docs/plugin-broker.md', 'website/README.md',
                                   'vendor/egui_commonmark/PATCH.md']]
files += sorted((ROOT / 'assets/licenses').glob('*.md'))


class HTMLLinks(HTMLParser):
    def __init__(self):
        super().__init__()
        self.targets = []

    def handle_starttag(self, tag, attrs):
        for key, value in attrs:
            if value and key in {'href', 'src'}:
                self.targets.append(value)
            if value and key == 'srcset':
                self.targets.extend(url for url, _ in srcset_candidates(value))


def anchors(path):
    """Generate heading IDs for the guides' GitHub-style section links."""
    result = set()
    counts = {}
    fence = None
    for line in path.read_text().splitlines():
        marker = re.match(r'^ {0,3}(`{3,}|~{3,})(.*)$', line)
        if marker:
            run, tail = marker.groups()
            if fence is None:
                fence = (run[0], len(run))
            elif run[0] == fence[0] and len(run) >= fence[1] and not tail.strip():
                fence = None
            continue
        if fence or not re.match(r'^#{1,6} ', line):
            continue
        heading = re.sub(r'^#+ | +#+$', '', line).lower()
        slug = re.sub(r'[^\w\- ]', '', heading).replace(' ', '-')
        count = counts.get(slug, 0)
        counts[slug] = count + 1
        result.add(f'{slug}-{count}' if count else slug)
    return result


errors = []
for path in files:
    if not path.is_file():
        errors.append(f'Missing guide: {path.name}')
        continue
    content = ''.join(line if not fenced else '\n' for line, fenced in markdown_lines(path.read_text()))
    content = PROSE_LINK.sub(lambda match: ' ' if match['code'] else match[0], content)
    html = HTMLLinks()
    html.feed(content)
    targets = [match['target'] or match['ref_target'] for match in PROSE_LINK.finditer(content)
               if match['target'] or match['ref_target']]
    targets.extend(html.targets)
    for target in targets:
        target = target.strip('<>')
        parsed = urlsplit(target)
        if parsed.scheme or parsed.netloc:
            continue
        resolved = path.parent / unquote(parsed.path) if parsed.path else path
        if not resolved.exists():
            errors.append(f'{path.relative_to(ROOT)}: missing {target}')
        elif parsed.fragment and resolved.suffix == '.md':
            if unquote(parsed.fragment) not in anchors(resolved):
                errors.append(f'{path.relative_to(ROOT)}: missing section {target}')
# Release versions go stale; only the changelog may name them. Toolchain pins are allowed.
for path in files:
    if path.name in {'CHANGELOG.md', 'PATCH.md'} or not path.is_file():
        continue
    for number, line in enumerate(path.read_text().splitlines(), 1):
        for match in re.finditer(r'(?<![\w.])v?\d+\.\d+\.\d+(?![\w.])', line):
            if not re.search(r'(Rust|Python|Zig) $', line[:match.start()]):
                errors.append(f'{path.name}:{number}: hard-coded version {match.group()}; '
                              'use X.Y.Z or link to CHANGELOG.md')
if errors:
    print('\n'.join(errors), file=sys.stderr)
    sys.exit(1)
print('Documentation links, assets, and section anchors passed.')
