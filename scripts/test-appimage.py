#!/usr/bin/env python3
"""Exercise detached AppImage windows without FUSE; run under xvfb-run."""
import argparse
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time


def recovered_drafts(manifest):
    session = json.loads(manifest.read_text(encoding='utf-8'))
    return [
        (manifest.parent / document['buffer']).read_text(encoding='utf-8')
        for tab in session['open']
        if (document := tab['document'])['dirty'] and document['path'] is None
    ]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('appimage', type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='hedit AppImage test ') as directory:
        work = Path(directory)
        env = dict(os.environ, WINIT_UNIX_BACKEND='x11', XDG_RUNTIME_DIR=str(work / 'runtime'), TMPDIR=str(work / 'scratch'))
        for name in ['runtime', 'scratch', 'config', 'data', 'cache', 'state']:
            (work / name).mkdir(mode=0o700)
        for kind in ['CONFIG', 'DATA', 'CACHE', 'STATE']:
            env[f'XDG_{kind}_HOME'] = str(work / kind.lower())
        for name in ['WAYLAND_DISPLAY', 'WAYLAND_SOCKET', 'APPIMAGE', 'APPDIR', 'APPIMAGE_EXTRACT_AND_RUN']:
            env.pop(name, None)
        config = work / 'config/hedit'; config.mkdir()
        (config / 'settings.json').write_text(json.dumps(dict(terminal_enabled=False, terminal_onboarding_complete=True)))
        file = work / 'note.txt'; file.write_text('AppImage window test\n')

        def xdo(*arguments, check=True):
            return subprocess.run(['xdotool', *arguments], env=env, check=check, capture_output=True, text=True, timeout=10)

        def windows():
            result = xdo('search', '--onlyvisible', '--class', '^hedit$', check=False)
            assert result.returncode in [0, 1], result.stderr
            return set(result.stdout.split())

        def wait_for(check):
            deadline = time.monotonic() + 30
            while not check():
                if time.monotonic() > deadline:
                    logs = '\n'.join(p.read_text(errors='replace')[-2000:] for p in work.rglob('hedit.log'))
                    raise AssertionError(f'AppImage window check timed out\n{logs}')
                time.sleep(.1)

        def keys(window, sequence):
            # Xvfb has no window manager to raise the focused window.
            # eframe waits for a visible window before processing its UI input.
            xdo('windowraise', window)
            xdo('windowfocus', '--sync', window)
            xdo('key', '--clearmodifiers', '--delay', '100', sequence)

        def launch(session, *paths):
            subprocess.run(
                [str(args.appimage.resolve()), '--appimage-extract-and-run', '--session-dir', str(session), *map(str, paths)],
                env=env, check=True, timeout=30,
            )

        try:
            # The initial command returns, but its detached window must remain usable.
            launch(work / 'session', file)
            wait_for(lambda: len(windows()) == 1)
            first, = windows()
            keys(first, 'ctrl+shift+n')
            wait_for(lambda: len(windows()) == 2)
            second, = windows() - {first}
            first_draft = 'Keep this AppImage note'
            xdo('windowraise', second)
            xdo('windowfocus', '--sync', second)
            xdo('type', '--clearmodifiers', '--delay', '25', first_draft)
            keys(first, 'ctrl+q')
            wait_for(lambda: windows() == {second})
            # Opening another window after the original mount is gone catches stale paths.
            keys(second, 'ctrl+shift+n')
            wait_for(lambda: len(windows()) == 2)
            third, = windows() - {second}
            second_draft = 'Another AppImage note'
            xdo('windowraise', third)
            xdo('windowfocus', '--sync', third)
            xdo('type', '--clearmodifiers', '--delay', '25', second_draft)
            for window in windows():
                keys(window, 'ctrl+q')
            wait_for(lambda: not windows())
            wait_for(lambda: not list((work / 'runtime').glob('hedit-appimage.*')))
            assert (work / 'session/session.json').is_file()
            sessions = list((work / 'windows').glob('*/session.json'))
            assert len(sessions) == 2, [str(p.relative_to(work)) for p in work.rglob('session.json')]
            drafts = [recovered_drafts(session) for session in sessions]
            assert sorted(drafts) == sorted([[first_draft], [second_draft]]), drafts
            for session, (draft,) in zip(sessions, drafts, strict=True):
                launch(session.parent)
                wait_for(lambda: len(windows()) == 1)
                restored, = windows()
                # Typing a suffix verifies that the editor actually restored the draft.
                keys(restored, 'ctrl+End')
                suffix = ' after restart'
                xdo('type', '--clearmodifiers', '--delay', '25', suffix)
                keys(restored, 'ctrl+q')
                wait_for(lambda: not windows())
                wait_for(lambda: not list((work / 'runtime').glob('hedit-appimage.*')))
                assert recovered_drafts(session) == [draft + suffix], session.relative_to(work)
            print('AppImage detach, new windows, original-window exit, recovery checkpoints, and runtime cleanup passed without FUSE.')
        finally:
            for window in windows():
                result = xdo('getwindowpid', window, check=False)
                if result.returncode == 0:
                    try:
                        os.kill(int(result.stdout.strip()), signal.SIGTERM)
                    except ProcessLookupError:
                        pass


if __name__ == '__main__':
    main()
