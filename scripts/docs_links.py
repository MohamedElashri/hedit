"""Markdown markup shared by the documentation tools."""
import re


PROSE_LINK = re.compile(
    r'(?P<code>(?<!`)(?P<ticks>`+)(?!`)(?:(?!\n[ \t]*\n)[\s\S])*?(?<!`)(?P=ticks)(?!`))'
    r'|(?P<markdown>\]\((?P<target><[^>\n]+>|[^\s)]+)'
    r'''(?P<title>[ \t]+(?:"[^"\n]*"|'[^'\n]*'|\([^()\n]*\)))?[ \t]*\))'''
    r'|(?P<label>^[ ]{0,3}\[(?!\^)[^\]\n]+\]:[ \t]*)(?P<ref_target><[^>\n]+>|\S+)'
    r'|(?P<tag><[a-zA-Z][\w:-]*(?=[\s/>])(?:[^<>"\']|"[^"]*"|\'[^\']*\')*>)',
    re.M,
)


def markdown_lines(body):
    """Yield each line with its fenced-code status."""
    fence = None
    for line in body.splitlines(keepends=True):
        marker = re.match(r'^ {0,3}(`{3,}|~{3,})(.*)$', line.rstrip('\r\n'))
        if marker:
            run, tail = marker.groups()
            if fence is None:
                fence = (run[0], len(run))
            elif run[0] == fence[0] and len(run) >= fence[1] and not tail.strip():
                fence = None
        yield line, marker is not None or fence is not None


def headings(text):
    """Read ATX headings outside code fences, with GitHub-style source anchors."""
    records, counts = [], {}
    for number, (line, fenced) in enumerate(markdown_lines(text)):
        if fenced:
            continue
        match = re.match(r'^(#{1,6}) (.+?)(?: +#+)?$', line.rstrip('\r\n'))
        if not match:
            continue
        level, title = len(match[1]), match[2]
        slug = re.sub(r'[^\w\- ]', '', title.lower()).replace(' ', '-')
        count = counts.get(slug, 0)
        counts[slug] = count + 1
        records.append((number, level, title, f'{slug}-{count}' if count else slug))
    return records


def srcset_candidates(value):
    whitespace = ' \t\n\r\f'
    index = 0
    while index < len(value):
        while index < len(value) and value[index] in whitespace + ',':
            index += 1
        start = index
        while index < len(value) and value[index] not in whitespace:
            index += 1
        url = value[start:index]
        if not url:
            break
        if url.endswith(','):
            yield url.rstrip(','), ''
            continue
        start = index
        depth = 0
        while index < len(value):
            char = value[index]
            if char == ',' and depth == 0:
                break
            if char == '(':
                depth += 1
            elif char == ')' and depth:
                depth -= 1
            index += 1
        yield url, value[start:index].strip(whitespace)
