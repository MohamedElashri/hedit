#!/usr/bin/env python3
"""Exercise the unpacked editor and its bundled SSH helper on a disposable host."""

import argparse
from contextlib import contextmanager
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import select
import signal
import subprocess
import sys
import unittest


SPEC = importlib.util.spec_from_file_location('remote_live', Path(__file__).with_name('test-remote-live.py'))
LIVE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(LIVE)


def sha256(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def verify_asset(path):
    check = path.with_name(path.name + '.sha256').read_text(encoding='ascii').split()
    if check != [sha256(path), path.name]:
        raise ValueError(f'Checksum or asset name does not match {path.name}.')


class PackageTests(LIVE.LiveTests):
    @contextmanager
    def open_editor(self, label, *, managed, error=None):
        fixture = self.base / label
        fixture.mkdir(mode=0o700)
        for directory in ['home', 'data', 'cache', 'config', 'runtime']:
            (fixture / directory).mkdir(mode=0o700)
        env = dict(os.environ, HOME=str(fixture / 'home'),
                   XDG_DATA_HOME=str(fixture / 'data'), XDG_CACHE_HOME=str(fixture / 'cache'),
                   XDG_CONFIG_HOME=str(fixture / 'config'), XDG_RUNTIME_DIR=str(fixture / 'runtime'))
        if sys.platform == 'linux':
            env['WINIT_UNIX_BACKEND'] = 'x11'
            env.pop('WAYLAND_DISPLAY', None)
        # Use the same startup handoff as the desktop launcher, so the test
        # owns the actual GUI process and can always reap it.
        session = fixture / 'session'
        session.mkdir(mode=0o700)
        launch = session / 'hedit-launch-package'
        launch.mkdir(mode=0o700)
        ready = launch / 'status.json'
        command = [str(LIVE.ARGS.editor), '--__hedit-detached', str(ready), '',
                   '--session-dir', str(session), '--ssh', 'lab',
                   '--ssh-config', str(LIVE.LAB.client_config), '--ssh-port', str(LIVE.LAB.port),
                   '--ssh-root', str(self.root), '--ssh-state', str(self.state)]
        if not managed:
            command += ['--ssh-helper', str(LIVE.ARGS.binary)]
        command.append('file')
        log = fixture / 'editor.log'
        with log.open('wb') as output:
            process = subprocess.Popen(command, env=env, stdin=subprocess.DEVNULL,
                                       stdout=output, stderr=output)
        try:
            LIVE.wait_for(lambda: ready.exists() or process.poll() is not None, seconds=30)
            self.assertTrue(ready.is_file(), log.read_text(errors='replace')[-4000:])
            status = json.loads(ready.read_text())
            if error is None:
                self.assertEqual(status, 'Ready', log.read_text(errors='replace')[-4000:])
                self.assertIsNone(process.poll())
            else:
                self.assertIn(error, status.get('Failed', ''), status)
                self.assertNotEqual(process.wait(timeout=5), 0)
            yield
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=5)

    @contextmanager
    def peer(self, helper):
        command = [str(helper), 'connect', '--host', 'lab', '--port', str(LIVE.LAB.port),
                   '--ssh-config', str(LIVE.LAB.client_config), '--helper', str(helper),
                   '--state', str(self.state)]
        with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL) as process:
            def call(expected=None, **request):
                process.stdin.write(json.dumps(request).encode() + b'\n')
                process.stdin.flush()
                self.assertTrue(select.select([process.stdout], [], [], 10)[0], request['op'])
                answer = json.loads(process.stdout.readline())
                if expected:
                    if 'Ok' in answer:
                        return answer['Ok']
                    self.assertEqual(answer, {'Err': expected})
                    return None
                self.assertIn('Ok', answer)
                return answer['Ok']

            try:
                yield call
            finally:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=5)

    def acquire(self, call):
        call(op='workspace', path=list(os.fsencode(self.root)))
        ownership = None

        def claim():
            nonlocal ownership
            ownership = call(expected='busy', op='acquire', takeover=False)
            return ownership is not None

        LIVE.wait_for(claim)
        return ownership['epoch']

    def text(self, call, doc):
        return call(op='read', document=doc, offset=0)['text']

    def stop_worker(self, pid):
        def alive():
            result = subprocess.run(['ps', '-p', str(pid), '-o', 'command='],
                                    capture_output=True, text=True, timeout=5)
            return result.returncode == 0 and str(self.state) in result.stdout

        self.assertTrue(alive())
        os.kill(pid, signal.SIGTERM)
        LIVE.wait_for(lambda: not alive())

    def test_packaged_managed_install_and_manual_open(self):
        self.root.joinpath('file').write_text('packaged workspace\n')
        install = LIVE.LAB.base / 'remote-home/.local/share/hedit/remote'
        self.assertFalse(install.exists())
        with self.open_editor('cold', managed=True):
            installed, = install.glob('*/*/hedit-remote')
            self.assertEqual(sha256(installed), sha256(LIVE.ARGS.binary))
            with self.peer(installed) as call:
                LIVE.wait_for(lambda: any(info['path'] == list(b'file') for info in call(op='list')['items']))
        with self.open_editor('manual', managed=False):
            with self.peer(LIVE.ARGS.binary) as call:
                self.assertEqual(len([doc for doc in call(op='list')['items'] if doc['path'] == list(b'file')]), 1)

    def test_packaged_upgrade_mismatch_and_rollback(self):
        old = LIVE.ARGS.legacy_helper
        if old is None:
            self.skipTest('provide the published 0.7.9 helper with --legacy-helper')
        self.root.joinpath('file').write_text('base\n')
        with self.peer(old) as call:
            previous = call(op='hello')
            epoch = self.acquire(call)
            doc = call(op='open', epoch=epoch, path=list(b'file'))['info']['document']
            call(op='apply', session=previous['session'], epoch=epoch, document=doc, sequence=1,
                 base_revision=0, action=dict(kind='edit', start=0, end=0, text='before upgrade '))
        with self.open_editor('mixed-helper', managed=False, error='protocol'):
            with self.peer(old) as call:
                self.assertEqual(call(op='hello')['worker_pid'], previous['worker_pid'])
                self.assertEqual(self.text(call, doc), 'before upgrade base\n')
        self.stop_worker(previous['worker_pid'])
        with self.open_editor('upgrade', managed=True):
            with self.peer(LIVE.ARGS.binary) as call:
                current = call(op='hello')
                self.assertEqual(current['session'], previous['session'])
                self.assertEqual(self.text(call, doc), 'before upgrade base\n')
        with self.peer(LIVE.ARGS.binary) as call:
            epoch = self.acquire(call)
            call(op='apply', session=current['session'], epoch=epoch, document=doc, sequence=2,
                 base_revision=1, action=dict(kind='edit', start=0, end=0, text='after upgrade '))
        self.stop_worker(current['worker_pid'])
        with self.peer(old) as call:
            self.assertEqual(call(op='hello')['session'], previous['session'])
            self.assertEqual(self.text(call, doc), 'after upgrade before upgrade base\n')
        self.assertEqual(self.root.joinpath('file').read_text(), 'base\n')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--editor', type=Path, required=True, help='Editor executable from the unpacked archive')
    parser.add_argument('--helper-asset', type=Path, required=True, help='Standalone helper beside its SHA-256 sidecar')
    parser.add_argument('--legacy-helper', type=Path, help='Checksummed 0.7.9 helper for migration checks')
    parser.add_argument('--work-dir', type=Path)
    parser.add_argument('--debug-server', action='store_true')
    args = parser.parse_args()
    if os.geteuid() == 0:
        parser.error('managed setup must be tested with a non-root SSH identity')
    args.editor = args.editor.resolve(strict=True)
    args.binary = args.editor.with_name('hedit-remote')
    verify_asset(args.helper_asset)
    if args.legacy_helper:
        args.legacy_helper = args.legacy_helper.resolve(strict=True)
        verify_asset(args.legacy_helper)
        assert LIVE.run(str(args.legacy_helper), '--version').stdout.strip() == b'hedit-remote 0.7.9'
    assert sha256(args.binary) == sha256(args.helper_asset), 'bundled and standalone helpers differ'
    LIVE.ARGS = args
    LIVE.LAB = LIVE.Lab()
    try:
        LIVE.LAB.start()
        suite = unittest.TestSuite(PackageTests(name) for name in (
            'test_packaged_managed_install_and_manual_open', 'test_packaged_upgrade_mismatch_and_rollback'))
        return 0 if unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful() else 1
    finally:
        LIVE.LAB.close()


if __name__ == '__main__':
    raise SystemExit(main())
