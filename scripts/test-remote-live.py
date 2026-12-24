#!/usr/bin/env python3
"""Real loopback OpenSSH and process-crash tests. Never uses the user's SSH home.

Run with a built helper and a separate --features test-faults binary. Requires
OpenSSH client/server/keygen and a supported host-local recovery filesystem.
Creates a server bound ONLY to 127.0.0.1 with temporary keys, config, and homes.
"""
import argparse
import base64
import binascii
import getpass
import hashlib
import json
import os
from pathlib import Path
import random
import select
import shlex
import shutil
import signal
import socket
import stat
import struct
import subprocess
import sys
import tempfile
import time
import unittest
import zlib

from remote_test_network import LoopbackShaper

ROOT = Path(__file__).resolve().parents[1]
MAX_FRAME = 65536
PROTOCOL_VERSION = 16
ARGS = None
LAB = None


def run(*args, **kwargs):
    return subprocess.run(args, check=True, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, timeout=15, **kwargs)


def wait_for(predicate, seconds=10):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if predicate():
            return
        time.sleep(0.01)
    raise AssertionError("timed out waiting for test boundary")


def available_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def config_value(value):
    """Quote one OpenSSH config argument, rather than a shell argument."""
    text = str(value)
    if any(c in text for c in ('\n', '\r', '\0', '%', '${')):
        raise ValueError('SSH fixture paths cannot contain control characters or OpenSSH expansion tokens; choose another --work-dir')
    return '"' + text.replace('\\', '\\\\').replace('"', '\\"') + '"'


def validate_fixture_ancestors(path):
    """Explain unsafe fixture placement before the recovery worker rejects it."""
    if os.name != 'posix':
        return
    path = Path(path).resolve()
    for directory in (*reversed(path.parents), path):
        info = directory.stat()
        if info.st_mode & 0o022 and not info.st_mode & stat.S_ISVTX:
            raise ValueError(
                f'SSH fixture ancestor is group/other-writable: {directory}. '
                'Choose --work-dir (or HEDIT_REMOTE_LIVE_DIR) beneath private ancestors '
                'on a supported local filesystem; recovery requires this too. '
                'Do not change shared checkout permissions just for this test.')


class Lab:
    def __init__(self):
        # /tmp is commonly tmpfs on Linux, which the recovery engine correctly
        # rejects. Prefer the checkout's filesystem; allow a different durable
        # filesystem without changing production recovery validation.
        work_dir = getattr(ARGS, "work_dir", None) or ROOT / "target/rl"
        work_dir = Path(work_dir).resolve()
        config_value(work_dir)
        work_dir.mkdir(parents=True, mode=0o700, exist_ok=True)
        # Short names leave room for the worker's Unix socket path.
        self.temp = tempfile.TemporaryDirectory(prefix="ssh-", dir=work_dir)
        self.base = Path(self.temp.name).resolve()
        self.remote_home = self.base / "remote-home"
        self.host_key = self.base / "host-key"
        self.client_key = self.base / "client-key"
        self.wrong_key = self.base / "wrong-host-key"
        self.server_port = available_port()
        self.port = self.server_port
        self.shaper = None
        self.forward_port = available_port()
        self.sshd = None
        self.log = None
        self.count = 0

    def start(self):
        validate_fixture_ancestors(self.base)
        rtt = getattr(ARGS, "rtt_ms", 0)
        bandwidth = getattr(ARGS, "bandwidth_mbps", 0)
        if rtt or bandwidth:
            self.shaper = LoopbackShaper(self.server_port, rtt, bandwidth)
            self.port = self.shaper.server_address[1]
        for key in [self.host_key, self.client_key, self.wrong_key]:
            run("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(key))
        authorized = self.base / "authorized_keys"
        authorized.write_bytes(self.client_key.with_suffix(".pub").read_bytes())
        authorized.chmod(0o600)
        self.known = self.base / "known_hosts"
        public = self.host_key.with_suffix(".pub").read_text().split()
        self.known.write_text(f"[127.0.0.1]:{self.port} {public[0]} {public[1]}\n")
        self.sentinel = self.base / "MUST_NOT_EXECUTE"
        self.client_config = self.base / "client.conf"
        self.client_config.write_text(f"""Host lab
    HostName 127.0.0.1
    User {getpass.getuser()}
    Port {self.port}
    IdentityFile {config_value(self.client_key)}
    IdentitiesOnly yes
    IdentityAgent none
    UserKnownHostsFile {config_value(self.known)}
    GlobalKnownHostsFile /dev/null
    StrictHostKeyChecking yes
    BatchMode yes
    PermitLocalCommand yes
    LocalCommand touch {shlex.quote(str(self.sentinel))}
    LocalForward 127.0.0.1:{self.forward_port} 127.0.0.1:1
""")
        config = self.base / "sshd.conf"
        self.remote_home.mkdir(mode=0o700)
        config.write_text(f"""Port {self.server_port}
ListenAddress 127.0.0.1
HostKey {config_value(self.host_key)}
AuthorizedKeysFile {config_value(authorized)}
PidFile {config_value(self.base / 'sshd.pid')}
PasswordAuthentication no
KbdInteractiveAuthentication no
PubkeyAuthentication yes
UsePAM no
PermitUserRC no
PermitUserEnvironment no
SetEnv {config_value('HOME=' + str(self.remote_home))} {config_value('ZDOTDIR=' + str(self.remote_home))} ENV=/dev/null BASH_ENV=/dev/null
# Test-only: authorized_keys lives in this fixture, outside a login home.
# Its containing directory is private and all keys are generated for this run.
StrictModes no
PermitRootLogin prohibit-password
AllowUsers {getpass.getuser()}
AllowAgentForwarding no
AllowTcpForwarding no
X11Forwarding no
PermitTunnel no
UseDNS no
LogLevel {"DEBUG3" if ARGS.debug_server else "VERBOSE" if getattr(ARGS, "test", None) == "test_candidate_mixed_load_timings" else "ERROR"}
""")
        executable = shutil.which("sshd") or "/usr/sbin/sshd"
        version = subprocess.run([executable, "-V"], capture_output=True, text=True, timeout=5)
        import re
        match = re.search(r"OpenSSH_(\d+)\.(\d+)", version.stdout + version.stderr)
        if match and tuple(map(int, match.groups())) >= (9, 8):
            with config.open("a") as stream:
                stream.write("PerSourcePenalties no\n")
        run(executable, "-t", "-f", str(config))
        self.log = (self.base / "sshd.log").open("wb")
        self.sshd = subprocess.Popen([executable, "-D", "-e", "-f", str(config)],
                                     stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                     stderr=self.log, start_new_session=True)
        def ready():
            if self.sshd.poll() is not None:
                raise RuntimeError("isolated sshd exited: " + (self.base / "sshd.log").read_text())
            try:
                with socket.create_connection(("127.0.0.1", self.server_port), timeout=0.1):
                    return True
            except OSError:
                return False
        try:
            wait_for(ready)
        except AssertionError as error:
            diagnostics = (self.base / "sshd.log").read_text()[-4096:]
            raise RuntimeError(f"Isolated sshd failed to accept a connection: {diagnostics}") from error

    def close(self):
        if self.shaper:
            self.shaper.close()
        if self.sshd is not None:
            self.sshd.terminate()
            try:
                self.sshd.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.sshd.kill()
                self.sshd.wait()
        if self.log:
            self.log.close()
        self.temp.cleanup()


class Wire:
    def __init__(self, state, helper, home, version=PROTOCOL_VERSION):
        command = f"exec {shlex.quote(str(helper))} bridge --state {shlex.quote(str(state))}"
        env = dict(os.environ, HOME=str(home))
        self.proc = subprocess.Popen([
            "/usr/bin/ssh", "-F", str(LAB.client_config), "-T",
            "-o", "PermitLocalCommand=no", "-o", "ClearAllForwardings=yes",
            "-o", "ControlPath=none", "-o", "ProxyCommand=none",
            "-o", "ProxyJump=none", "--", "lab", command],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            env=env, bufsize=0)
        self.next_id = 0
        self.version = version
        try:
            self.hello = self.call(op="hello")
        except BaseException as error:
            self.close()
            raise AssertionError(f"{error}; SSH diagnostic: {self.diagnostic!r}") from error
        self.session = self.hello["session"]

    def send(self, **request):
        self.next_id += 1
        data = json.dumps(dict(version=self.version, id=self.next_id, request=request),
                          ensure_ascii=False, separators=(",", ":")).encode()
        assert 0 < len(data) <= MAX_FRAME
        self.proc.stdin.write(struct.pack(">I", len(data)) + data)
        self.proc.stdin.flush()
        return self.next_id

    def exact(self, count):
        data = bytearray()
        end = time.monotonic() + 10
        while len(data) < count:
            remaining = end - time.monotonic()
            if remaining <= 0 or not select.select([self.proc.stdout], [], [], remaining)[0]:
                raise AssertionError("SSH reply timed out")
            part = os.read(self.proc.stdout.fileno(), count - len(data))
            if not part:
                raise AssertionError("SSH closed before reply")
            data.extend(part)
        return data

    def receive(self):
        length = struct.unpack(">I", self.exact(4))[0]
        assert 0 < length <= MAX_FRAME
        reply = json.loads(self.exact(length))
        assert reply["version"] == self.version and reply["id"] == self.next_id
        return reply["result"]

    def call(self, **request):
        self.send(**request)
        result = self.receive()
        if "Err" in result:
            raise AssertionError(f"unexpected helper error: {result['Err']}")
        return result["Ok"]

    def start_root_listing(self, session, epoch):
        return self.call(op="task_start", session=session, epoch=epoch,
                         call={"File": {"path": [], "query": "List"}})["id"]

    def close(self):
        if self.proc.poll() is None:
            self.proc.kill()
        self.proc.wait(timeout=5)
        if not hasattr(self, "diagnostic"):
            self.diagnostic = self.proc.stderr.read(4096).decode(errors="replace")
        for stream in [self.proc.stdin, self.proc.stdout]:
            stream.close()
        self.proc.stderr.close()


class LiveTests(unittest.TestCase):
    def setUp(self):
        LAB.count += 1
        self.base = LAB.base / f"c{LAB.count}"
        self.base.mkdir(mode=0o700)
        self.root = self.base / "project"
        self.root.mkdir()
        self.home = self.base / "client-home"
        self.home.mkdir(mode=0o700)
        self.state = self.base / "state"
        self.workers = []
        self.wires = []
        self.clients = []
        self.auto_pid = None

    def tearDown(self):
        for client in self.clients:
            if client.poll() is None:
                client.kill()
            client.wait(timeout=5)
            client.stdin.close()
            client.stdout.close()
        for wire in self.wires:
            wire.close()
        for worker in self.workers:
            if worker.poll() is None:
                worker.kill()
            worker.wait(timeout=5)
        if self.auto_pid is not None:
            # PID comes only from our fixed helper on this isolated loopback server.
            command = run("ps", "-p", str(self.auto_pid), "-o", "command=").stdout.decode()
            self.assertIn(str(self.state), command)
            os.kill(self.auto_pid, signal.SIGTERM)
        elif not self.workers and (self.state / "worker.pid").exists():
            # Also clean up when a bootstrap/handshake fails before Hello.
            pid = int((self.state / "worker.pid").read_text())
            process = subprocess.run(["ps", "-p", str(pid), "-o", "command="],
                                     capture_output=True, text=True, timeout=5)
            if process.returncode == 0 and str(self.state) in process.stdout:
                os.kill(pid, signal.SIGTERM)

    def worker(self, stage=None, *, helper=None):
        marker = self.base / "gate"
        env = dict(PATH="/usr/bin:/bin", LC_ALL="C")
        executable = helper or (ARGS.fault_binary if stage else ARGS.binary)
        if stage:
            self.assertIsNotNone(executable, "--fault-binary required for deterministic crash tests")
            env.update(HEDIT_REMOTE_TEST_STAGE=stage, HEDIT_REMOTE_TEST_GATE=str(marker))
        proc = subprocess.Popen([str(executable), "worker", "--state", str(self.state)],
                                stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                stderr=subprocess.DEVNULL, env=env, start_new_session=True)
        self.workers.append(proc)
        def ready():
            if proc.poll() is not None:
                raise AssertionError("worker exited before readiness; check recovery filesystem support")
            return (self.state / "session.sock").exists()
        # A stale socket after SIGKILL is removed/rebound by the new worker.
        wait_for(ready)
        def listening():
            try:
                with socket.socket(socket.AF_UNIX) as probe:
                    probe.connect(str(self.state / "session.sock"))
                return True
            except OSError:
                return False
        wait_for(listening)
        return proc, marker

    def wire(self, *, helper=None, version=PROTOCOL_VERSION):
        wire = Wire(self.state, helper or ARGS.binary, self.home, version)
        self.wires.append(wire)
        return wire

    def document(self, wire, text="base\r\nب🦀"):
        self.root.joinpath("file").write_bytes(text.encode())
        wire.call(op="workspace", path=list(os.fsencode(self.root)))
        epoch = wire.call(op="acquire", takeover=False)["epoch"]
        doc = wire.call(op="open", epoch=epoch, path=list(b"file"))["info"]["document"]
        return epoch, doc

    def test_v079_helper_upgrade_and_rollback_preserve_workspace(self):
        if ARGS.v079_binary is None:
            self.skipTest("provide the released 0.7.9 helper with --v079-binary")
        old_helper = ARGS.v079_binary
        old_version = 5
        old_worker, _ = self.worker(helper=old_helper)
        old = self.wire(helper=old_helper, version=old_version)
        old_epoch, document = self.document(old, "base")
        old.call(**self.edit(old, old_epoch, document, text="before upgrade 🦀\n"))
        scratch = old.call(op="scratch", epoch=old_epoch)["info"]["document"]
        old.call(**self.edit(old, old_epoch, scratch, text="unsaved scratchpad"))
        self.root.joinpath("file").unlink()

        # A mismatched bridge must leave the existing worker and writer intact.
        with self.assertRaises(AssertionError):
            self.wire()
        self.assertEqual(self.text(old, document), "before upgrade 🦀\nbase")
        original_session = old.session
        old.close()
        old_worker.terminate()
        old_worker.wait(timeout=5)

        new_worker, _ = self.worker()
        new = self.wire()
        self.assertEqual(new.session, original_session)
        new.call(op="workspace", path=list(os.fsencode(self.root)))
        new_epoch = new.call(op="acquire", takeover=False)["epoch"]
        self.assertGreater(new_epoch, old_epoch)
        self.assertEqual(self.text(new, document), "before upgrade 🦀\nbase")
        self.assertEqual(self.text(new, scratch), "unsaved scratchpad")
        new.call(**self.edit(new, new_epoch, document, sequence=2, text="after upgrade\n"))
        view = {"active": document, "fixture_cursor": 8}
        new.call(op="metadata", epoch=new_epoch, value=view)
        new.call(op="save", session=new.session, epoch=new_epoch, document=scratch,
                 sequence=1, operation="a" * 64, target=list(b"recovered.txt"))
        new.close()
        new_worker.terminate()
        new_worker.wait(timeout=5)

        self.worker(helper=old_helper)
        rolled_back = self.wire(helper=old_helper, version=old_version)
        self.assertEqual(rolled_back.session, original_session)
        rolled_back.call(op="workspace", path=list(os.fsencode(self.root)))
        epoch = rolled_back.call(op="acquire", takeover=False)["epoch"]
        self.assertGreater(epoch, new_epoch)
        self.assertEqual(self.text(rolled_back, document), "after upgrade\nbefore upgrade 🦀\nbase")
        self.assertEqual(rolled_back.call(op="metadata", epoch=epoch, value=None)["value"], view)
        saved = rolled_back.call(op="open", epoch=epoch, path=list(b"recovered.txt"))["info"]
        self.assertEqual(saved["document"], scratch)
        self.assertFalse(saved["dirty"])
        self.assertEqual(self.root.joinpath("recovered.txt").read_text(), "unsaved scratchpad")

    def edit(self, wire, epoch, doc, sequence=1, text="pending", session=None):
        return dict(op="apply", session=session or wire.session, epoch=epoch, document=doc,
                    sequence=sequence, base_revision=sequence-1,
                    action=dict(kind="edit", start=0, end=0, text=text))

    def text(self, wire, doc):
        result = ""
        while True:
            page = wire.call(op="read", document=doc, offset=len(result.encode()))
            result += page["text"]
            if page["eof"]:
                return result

    def test_auto_started_worker_survives_client_sigkill_and_source_deletion(self):
        wire = self.wire()
        self.auto_pid = wire.hello["worker_pid"]
        epoch, doc = self.document(wire)
        wire.call(**self.edit(wire, epoch, doc, text="RECOVERY_CANARY"))
        wire.close()
        self.root.joinpath("file").unlink()
        wire = self.wire()
        self.assertEqual(wire.call(op="list")["items"][0]["revision"], 1)
        self.assertEqual(self.text(wire, doc), "RECOVERY_CANARYbase\r\nب🦀")
        for path in self.home.rglob("*"):
            if path.is_file():
                self.assertNotIn(b"RECOVERY_CANARY", path.read_bytes())

    def test_takeover_fences_old_writer_and_session_identity_rejects_reused_sequences(self):
        self.worker()
        first = self.wire()
        epoch, doc = self.document(first)
        second = self.wire()
        second.send(op="acquire", takeover=False)
        self.assertEqual(second.receive(), {"Err": "busy"})
        new_epoch = second.call(op="acquire", takeover=True)["epoch"]
        self.assertGreater(new_epoch, epoch)
        first.send(**self.edit(first, epoch, doc))
        self.assertEqual(first.receive(), {"Err": "fenced"})
        first.send(op="save_status", session=first.session, epoch=epoch, document=doc,
                   sequence=0, operation="a" * 64, path=list(b"file"))
        self.assertEqual(first.receive(), {"Err": "fenced"})
        first.send(op="manifest", epoch=epoch)
        self.assertEqual(first.receive(), {"Err": "fenced"})
        second.send(**self.edit(second, new_epoch, doc, session="0"*64))
        self.assertEqual(second.receive(), {"Err": "conflict"})
        second.call(**self.edit(second, new_epoch, doc, text="once"))
        second.call(**self.edit(second, new_epoch, doc, text="once"))
        self.assertEqual(self.text(second, doc), "oncebase\r\nب🦀")

    def test_worker_kill_before_commit_restores_prior_revision(self):
        worker, marker = self.worker("before_commit")
        wire = self.wire()
        epoch, doc = self.document(wire)
        wire.send(**self.edit(wire, epoch, doc))
        wait_for(marker.exists)
        wire.close()
        worker.kill()
        worker.wait(timeout=5)
        self.worker()
        recovered = self.wire()
        self.assertEqual(self.text(recovered, doc), "base\r\nب🦀")
        self.assertEqual(recovered.call(op="list")["items"][0]["revision"], 0)

    def test_worker_kill_after_commit_before_ack_restores_once_with_undo(self):
        worker, marker = self.worker("after_commit")
        wire = self.wire()
        epoch, doc = self.document(wire)
        original_session = wire.session
        wire.send(**self.edit(wire, epoch, doc, text="once"))
        wait_for(marker.exists)
        wire.close()
        worker.kill()
        worker.wait(timeout=5)
        self.root.joinpath("file").unlink()
        self.worker()
        recovered = self.wire()
        self.assertEqual(recovered.session, original_session)
        epoch = recovered.call(op="acquire", takeover=True)["epoch"]
        recovered.call(**self.edit(recovered, epoch, doc, text="once"))
        self.assertEqual(self.text(recovered, doc), "oncebase\r\nب🦀")
        recovered.call(op="apply", session=recovered.session, epoch=epoch, document=doc,
                       sequence=2, base_revision=1, action=dict(kind="undo"))
        self.assertEqual(self.text(recovered, doc), "base\r\nب🦀")

    def notebook_fixture(self, image=None):
        path = self.root / "plot.ipynb"
        data = {"nbformat": 4, "nbformat_minor": 5, "metadata": {}, "cells": [{
            "id": "plot", "cell_type": "code", "metadata": {}, "source": ["before\n"],
            "execution_count": 1, "outputs": [{"output_type": "display_data", "metadata": {},
                                              "data": {"image/png": image or "A" * (6 * 1024 * 1024)}}],
        }]}
        original = json.dumps(data).encode()
        path.write_bytes(original)
        run("git", "-C", str(self.root), "init", "-q")
        run("git", "-C", str(self.root), "add", "--", path.name)
        return path, original

    def test_notebook_lost_receipt_then_save_and_git_review(self):
        path, original = self.notebook_fixture()
        worker, marker = self.worker("after_commit")
        wire = self.wire()
        wire.call(op="workspace", path=list(os.fsencode(self.root)))
        epoch = wire.call(op="acquire", takeover=False)["epoch"]
        name = list(os.fsencode(path.name))
        doc = wire.call(op="open", epoch=epoch, path=name)["info"]["document"]
        start = original.index(b'"before\\n"') + 1
        edit = self.edit(wire, epoch, doc)
        edit["action"] = dict(kind="edit_bytes", start=start, end=start + 6, text="after")
        self.assertLess(len(json.dumps(edit)), 4096)
        wire.send(**edit)
        wait_for(marker.exists)
        wire.close()
        worker.kill()
        worker.wait(timeout=5)

        self.worker()
        recovered = self.wire()
        self.assertEqual(recovered.session, wire.session)
        recovered.call(op="workspace", path=list(os.fsencode(self.root)))
        epoch = recovered.call(op="acquire", takeover=True)["epoch"]
        edit["epoch"] = epoch
        recovered.call(**edit)
        recovered.call(op="save", session=recovered.session, epoch=epoch, document=doc,
                       sequence=1, operation="a" * 64, target=None)
        self.assertEqual(path.read_bytes(), original[:start] + b"after" + original[start + 6:])
        recovered.call(op="trust", epoch=epoch, allow=True)
        task = recovered.call(op="task_start", session=recovered.session, epoch=epoch,
                              call={"Git": {"path": [], "query": {"NotebookReview": {
                                  "selection": {"path": name, "kind": "Working", "original": None},
                                  "offset": 0, "identity": None,
                              }}}})["id"]
        responses = []

        def complete():
            response = recovered.call(op="task_poll", id=task)
            if response["kind"] == "task_result":
                responses.append(response["result"])
                return True
            return False

        wait_for(complete)
        review = responses[0]["Ok"]["git_notebook_review"]["page"]
        self.assertEqual(review["total"], 1)
        self.assertEqual(review["changes"][0]["after"], "after\n")
        self.assertFalse(review["changes"][0]["outputs"])
        recovered.call(op="apply", session=recovered.session, epoch=epoch, document=doc,
                       sequence=2, base_revision=1, action=dict(kind="undo"))
        self.assertIn('"before\\n"', recovered.call(op="read", document=doc, offset=0)["text"])

    def test_notebook_client_outline_and_edit_timings(self):
        if ARGS.test != "test_notebook_client_outline_and_edit_timings":
            self.skipTest("run explicitly to measure a candidate notebook network profile")
        # A real, high-entropy PNG measures transfer rather than how well a
        # repeated character compresses. Its base64 is about 6 MiB.
        def chunk(tag, data):
            return (struct.pack(">I", len(data)) + tag + data
                    + struct.pack(">I", binascii.crc32(tag + data)))

        width, height = 1536, 1024
        rng = random.Random(42)
        pixels = b"".join(b"\x00" + rng.randbytes(width * 3) for _ in range(height))
        png = (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
               + chunk(b"IDAT", zlib.compress(pixels, 1)) + chunk(b"IEND", b""))
        notebook, original = self.notebook_fixture(base64.b64encode(png).decode("ascii"))
        (self.root / "while-loading.txt").write_text("parallel edit\n")
        result = subprocess.run(
            [str(ARGS.probe_binary), str(LAB.client_config), str(ARGS.binary), str(self.state),
             str(self.root), str(LAB.port), "notebook_timings"],
            capture_output=True, text=True, timeout=120,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("SSH notebook ms", result.stdout)
        self.assertEqual(notebook.read_bytes(), original.replace(b'before\\n', b'after\\n', 1))
        if ARGS.rtt_ms >= 50:
            self.assertIn("overlap=1", result.stdout)
        if ARGS.require_latency_budget:
            line = next(line for line in result.stdout.splitlines() if line.startswith("SSH notebook ms: "))
            metrics = {name: int(value) for name, value in (pair.split("=") for pair in line.split(": ")[1].split())}
            self.assertLessEqual(metrics["editable"], 2000, "time to edit a notebook with large saved outputs")
            self.assertLessEqual(metrics["durable_edit"], 350, "durable notebook edit before JSON hydration")
            self.assertLessEqual(metrics["save"], 1500, "save notebook without fetching JSON")
            self.assertGreaterEqual(metrics["mixed_edits"], 3)
            self.assertLessEqual(metrics["mixed_durable"], 350, "durable edit during notebook hydration")
        print(f"\n{result.stdout.strip()}", flush=True)

    def test_client_kill_before_commit_does_not_cancel_accepted_edit(self):
        _, marker = self.worker("before_commit")
        wire = self.wire()
        epoch, doc = self.document(wire)
        wire.send(**self.edit(wire, epoch, doc, text="survived"))
        wait_for(marker.exists)
        wire.close()
        marker.with_suffix(".continue").touch()
        recovered = self.wire()
        self.assertEqual(self.text(recovered, doc), "survivedbase\r\nب🦀")

    def test_production_client_blocks_local_command_forwarding_and_unknown_host(self):
        self.worker()
        command = [str(ARGS.binary), "connect", "--host", "lab", "--port", str(LAB.port),
                   "--helper", str(ARGS.binary), "--state", str(self.state),
                   "--ssh-config", str(LAB.client_config)]
        env = dict(os.environ, HOME=str(self.home))
        result = run(*command, input=b'{"op":"ping"}\n', env=env)
        self.assertEqual(json.loads(result.stdout), {"Ok": {"kind": "pong"}})
        self.assertFalse(LAB.sentinel.exists())
        with socket.socket() as s:
            self.assertNotEqual(s.connect_ex(("127.0.0.1", LAB.forward_port)), 0)
        original = LAB.known.read_bytes()
        wrong = LAB.wrong_key.with_suffix(".pub").read_text().split()
        changed = f"[127.0.0.1]:{LAB.port} {wrong[0]} {wrong[1]}\n".encode()
        try:
            for contents in [b"", changed]:
                LAB.known.write_bytes(contents)
                result = subprocess.run(command, input=b'{"op":"ping"}\n', stdout=subprocess.PIPE,
                                        stderr=subprocess.PIPE, timeout=15, env=env)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(result.stdout, b"")
        finally:
            LAB.known.write_bytes(original)

    def test_actual_client_process_kill_preserves_accepted_edits(self):
        _, marker = self.worker("before_commit")
        client = subprocess.Popen([
            str(ARGS.binary), "connect", "--host", "lab", "--port", str(LAB.port),
            "--helper", str(ARGS.binary), "--state", str(self.state),
            "--ssh-config", str(LAB.client_config)], stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            env=dict(os.environ, HOME=str(self.home)))
        self.clients.append(client)
        def call(**request):
            client.stdin.write(json.dumps(request).encode() + b"\n")
            client.stdin.flush()
            self.assertTrue(select.select([client.stdout], [], [], 10)[0])
            result = json.loads(client.stdout.readline())
            self.assertIn("Ok", result)
            return result["Ok"]
        session = call(op="hello")["session"]
        self.root.joinpath("file").write_text("base")
        call(op="workspace", path=list(os.fsencode(self.root)))
        epoch = call(op="acquire", takeover=False)["epoch"]
        doc = call(op="open", epoch=epoch, path=list(b"file"))["info"]["document"]
        client.stdin.write(json.dumps(dict(op="apply", session=session, epoch=epoch,
            document=doc, sequence=1, base_revision=0,
            action=dict(kind="edit", start=0, end=0, text="after-client-crash"))).encode()+b"\n")
        client.stdin.flush()
        wait_for(marker.exists)
        client.kill()
        client.wait(timeout=5)
        marker.with_suffix(".continue").touch()
        recovered = self.wire()
        self.assertEqual(self.text(recovered, doc), "after-client-crashbase")

    def test_production_client_bootstraps_quoted_install_and_state_paths(self):
        helper = self.base / "helper with ' quote"
        shutil.copy2(ARGS.binary, helper)
        helper.chmod(0o700)
        self.state = self.base / "state with ' quote"
        result = run(str(ARGS.binary), "connect", "--host", "lab", "--port", str(LAB.port),
                     "--helper", str(helper), "--state", str(self.state),
                     "--ssh-config", str(LAB.client_config), input=b'{"op":"ping"}\n',
                     env=dict(os.environ, HOME=str(self.home)))
        self.assertEqual(json.loads(result.stdout), {"Ok": {"kind": "pong"}})
        self.assertTrue((self.state / "worker.pid").is_file())

    def test_peer_limit_rejects_excess_without_stalling_existing_clients(self):
        self.worker()
        peers = [self.wire() for _ in range(16)]
        with self.assertRaises(AssertionError):
            self.wire()
        self.assertEqual(peers[0].call(op="ping"), {"kind": "pong"})

    def test_explorer_and_search_use_primary_session_at_peer_limit(self):
        self.root.joinpath("file").write_text("base")
        self.primary_session_probe("session_file_search", "SESSION_FILE_SEARCH_OK")

    def test_trusted_git_uses_primary_session_at_peer_limit(self):
        run("git", "-C", str(self.root), "init", "-b", "main")
        self.root.joinpath("file").write_text("base")
        run("git", "-C", str(self.root), "add", "file")
        self.root.joinpath("file").write_text("changed")
        self.primary_session_probe("session_git", "SESSION_GIT_OK")

    def builtin_build_fixture(self):
        self.root.joinpath("build report.py").write_text(
            "import os, sys\nprint(os.path.basename(sys.argv[0]))\nraise SystemExit(7)\n"
        )

    def test_build_cancel_and_rerun_use_primary_session_at_peer_limit(self):
        self.root.joinpath("file").write_text("base")
        self.builtin_build_fixture()
        self.primary_session_probe("session_build", "SESSION_BUILD_OK")

    def test_terminal_uses_primary_session_at_peer_limit(self):
        self.root.joinpath("file").write_text("base")
        self.primary_session_probe("session_terminal", "SESSION_TERMINAL_OK")

    def primary_session_probe(self, mode, marker, timeout=15):
        self.worker()
        # Leave one peer for the editor. A second bridge would hit the limit.
        peers = [self.wire() for _ in range(15)]
        result = subprocess.run(
            [str(ARGS.probe_binary), str(LAB.client_config), str(ARGS.binary), str(self.state),
             str(self.root), str(LAB.port), mode],
            capture_output=True, text=True, timeout=timeout,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn(marker, result.stdout)
        self.assertEqual(peers[0].call(op="ping"), {"kind": "pong"})

    def test_abandoned_primary_tasks_release_slots_without_disconnect(self):
        wire = self.wire()
        epoch, _ = self.document(wire)
        for _ in range(10):
            task = wire.start_root_listing(wire.session, epoch)
            wire.call(op="task_cancel", id=task)

            def released():
                wire.send(op="task_poll", id=task)
                return wire.receive() == {"Err": "missing"}

            wait_for(released)
        self.assertEqual(wire.call(op="ping"), {"kind": "pong"})

    def test_worker_crash_after_source_publication_reconciles_save(self):
        worker, marker = self.worker("save_after_publish")
        wire = self.wire()
        epoch, doc = self.document(wire, "base")
        wire.call(**self.edit(wire, epoch, doc, text="saved "))
        operation = "a" * 64
        wire.send(op="save", session=wire.session, epoch=epoch, document=doc,
                  sequence=1, operation=operation, target=None)
        wait_for(marker.exists)
        self.assertEqual(self.root.joinpath("file").read_text(), "saved base")
        wire.close(); worker.kill(); worker.wait(timeout=5)
        self.worker()
        recovered = self.wire()
        recovered.call(op="workspace", path=list(os.fsencode(self.root)))
        epoch = recovered.call(op="acquire", takeover=False)["epoch"]
        info = recovered.call(op="list")["items"][0]
        self.assertFalse(info["dirty"])
        outcome = recovered.call(op="save_status", session=recovered.session, epoch=epoch,
                                 document=doc, sequence=1, operation=operation,
                                 path=list(b"file"))["outcome"]
        self.assertEqual(outcome, {"state": "committed", "info": info})
        recovered.call(op="save", session=recovered.session, epoch=epoch, document=doc,
                       sequence=1, operation=operation, target=None)
        self.assertEqual(self.text(recovered, doc), "saved base")

    def test_editor_reconciles_save_as_after_worker_crash(self):
        self.reconcile_editor_save("save_after_publish", "recover_saved")

    def test_editor_keeps_dirty_text_when_save_never_published(self):
        self.reconcile_editor_save("save_before_publish", "recover_unsaved")

    def test_manual_reconnect_delivers_previous_save_receipt(self):
        self.reconcile_editor_save("save_after_publish", "recover_saved_manually")

    def reconcile_editor_save(self, stage, mode):
        worker, marker = self.worker(stage)
        source = self.root / "file"
        target = self.root / "save-result.txt"
        source.write_text("base")
        process = subprocess.Popen(
            [str(ARGS.probe_binary), str(LAB.client_config), str(ARGS.binary), str(self.state),
             str(self.root), str(LAB.port), mode],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        )
        self.clients.append(process)
        wait_for(marker.exists)
        if stage == "save_before_publish":
            self.assertFalse(target.exists())
            # Identical bytes from an outside write are not a save receipt.
            target.write_text("SAVED_ONCEbase")
        else:
            self.assertEqual(target.read_text(), "SAVED_ONCEbase")
        identity = target.stat().st_ino
        worker.kill()
        worker.wait(timeout=5)
        manual = mode == "recover_saved_manually"
        if manual:
            self.assertTrue(select.select([process.stdout], [], [], 10)[0],
                            "editor did not pause for manual reconnect")
            self.assertEqual(process.stdout.readline(), b"READY_TO_RECONNECT\n")
        self.worker()
        stdout, stderr = process.communicate(input=b"x" if manual else None, timeout=40)
        self.assertEqual(process.returncode, 0, stderr.decode())
        self.assertIn(b"SAVE_RECONCILIATION_OK", stdout)
        self.assertEqual(source.read_text(), "base")
        self.assertEqual(target.read_text(), "SAVED_ONCEbase")
        self.assertEqual(target.stat().st_ino, identity, "Save was unexpectedly repeated")
        self.assertEqual(list(self.root.glob(".hedit-*")), [])

    def test_worker_crash_during_compaction_preserves_last_commit(self):
        for stage in ["compact_before_commit", "compact_after_commit"]:
            with self.subTest(stage=stage):
                # Separate state/workspace for each deterministic crash boundary.
                self.state = self.base / stage
                self.root = self.base / (stage + "-root"); self.root.mkdir()
                worker, marker = self.worker(stage)
                if marker.exists(): marker.unlink()
                wire = self.wire(); epoch, doc = self.document(wire, "base")
                for sequence in range(1, 512):
                    wire.call(**self.edit(wire, epoch, doc, sequence=sequence, text="x"))
                wire.send(**self.edit(wire, epoch, doc, sequence=512, text="x"))
                wait_for(marker.exists); wire.close(); worker.kill(); worker.wait(timeout=5)
                self.worker(); recovered = self.wire()
                self.assertEqual(self.text(recovered, doc), "x" * 512 + "base")
                epoch = recovered.call(op="acquire", takeover=False)["epoch"]
                recovered.call(**self.edit(recovered, epoch, doc, sequence=512, text="x"))
                recovered.call(op="apply", session=recovered.session, epoch=epoch,
                               document=doc, sequence=513, base_revision=512, action=dict(kind="undo"))
                self.assertEqual(self.text(recovered, doc), "x" * 511 + "base")
                recovered.close()
                for process in self.workers:
                    if process.poll() is None: process.terminate(); process.wait(timeout=5)

    def test_service_authorization_and_disconnected_job_cleanup(self):
        wire = self.wire(); epoch, _ = self.document(wire)
        token = wire.call(op="acquire", takeover=False)["token"]
        wire.send(op="process_start", session=wire.session, epoch=epoch,
                  directory=[], command="printf forbidden", file=None, cols=80, rows=24)
        self.assertEqual(wire.receive(), {"Err": "permission"})
        service = self.wire()
        service.send(op="bind", session=wire.session, epoch=epoch, token="0" * 64)
        self.assertEqual(service.receive(), {"Err": "fenced"})
        service.call(op="bind", session=wire.session, epoch=epoch, token=token)
        service.send(op="trust", epoch=epoch, allow=True)
        self.assertEqual(service.receive(), {"Err": "fenced"})
        wire.call(op="trust", epoch=epoch, allow=True)
        process = service.call(op="process_start", session=wire.session, epoch=epoch,
                               directory=[], command="printf started; sleep 60", file=None,
                               cols=80, rows=24)["id"]
        service.close()
        def removed():
            wire.send(op="process_poll", id=process)
            return wire.receive() == {"Err": "missing"}
        wait_for(removed)
        # Abandon more tasks than the session cap; finished abandoned jobs must
        # be reclaimed, including when their result was never polled.
        for _ in range(12):
            peer = self.wire()
            peer.call(op="bind", session=wire.session, epoch=epoch, token=token)
            peer.start_root_listing(wire.session, epoch)
            peer.close()
            time.sleep(0.02)
        wire.call(op="ping")

    def test_editor_automatic_reconnect_replays_lost_receipt_once(self):
        _, marker = self.worker("after_commit")
        self.root.joinpath("file").write_text("base")
        probe = ARGS.probe_binary
        process = subprocess.Popen([str(probe), str(LAB.client_config), str(ARGS.binary),
                                    str(self.state), str(self.root), str(LAB.port), "recover_pending_auto"],
                                   stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        self.clients.append(process)
        wait_for(marker.exists)
        listing = run("ps", "-axo", "pid=,ppid=,command=").stdout.decode()
        children = []
        for row in listing.splitlines():
            fields = row.split(None, 2)
            if len(fields) == 3 and int(fields[1]) == process.pid and fields[2].startswith("/usr/bin/ssh "):
                children.append(int(fields[0]))
        self.assertEqual(len(children), 1)
        os.kill(children[0], signal.SIGKILL)
        marker.with_suffix(".continue").touch()
        stdout, stderr = process.communicate(timeout=30)
        self.assertEqual(process.returncode, 0, stderr.decode())
        self.assertIn(b"PENDING_RECONCILIATION_OK", stdout)
        self.assertEqual(self.root.joinpath("file").read_text(), "PENDING_ONCEbase")
        print(f"\n{stdout.decode().splitlines()[0]}", flush=True)

    def test_editor_detects_external_changes_during_continuous_work(self):
        source = self.root / "file"
        source.write_text("base")
        probe = ARGS.probe_binary
        process = subprocess.Popen(
            [str(probe), str(LAB.client_config), str(ARGS.binary), str(self.state),
             str(self.root), str(LAB.port), "continuous_work"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        )
        self.clients.append(process)
        self.assertTrue(select.select([process.stdout], [], [], 10)[0], "probe readiness timed out")
        self.assertEqual(process.stdout.readline(), b"CHANGE_POLL_READY\n")
        source.write_text("changed externally")
        process.stdin.write(b"x")
        process.stdin.flush()
        stdout, stderr = process.communicate(timeout=15)
        self.assertEqual(process.returncode, 0, stderr.decode())
        self.assertIn(b"CHANGE_POLL_OK", stdout)

    def test_editor_flush_frontier_allows_later_edits_behind_a_delayed_read(self):
        worker, _ = self.worker()
        self.root.joinpath("file").write_text("base")
        probe = ARGS.probe_binary
        process = subprocess.Popen([str(probe), str(LAB.client_config), str(ARGS.binary),
                                    str(self.state), str(self.root), str(LAB.port), "barrier_frontier"],
                                   stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        self.clients.append(process)
        def line():
            self.assertTrue(select.select([process.stdout], [], [], 10)[0], "probe boundary timed out")
            return process.stdout.readline()
        self.assertEqual(line(), b"FRONTIER_READY\n")
        os.kill(worker.pid, signal.SIGSTOP)
        try:
            process.stdin.write(b"x")
            process.stdin.flush()
            self.assertEqual(line(), b"EDIT_QUEUED\n")
        finally:
            os.kill(worker.pid, signal.SIGCONT)
        stdout, stderr = process.communicate(timeout=30)
        self.assertEqual(process.returncode, 0, stderr.decode())
        self.assertIn(b"BARRIER_FRONTIER_OK", stdout)
        self.assertEqual(self.root.joinpath("file").read_text(), "FRONTIER_ONCEbase")

    def test_unlisted_clean_baselines_stay_closed_and_unsaved_drafts_reopen(self):
        self.root.joinpath("file").write_text("baseline")
        probe = ARGS.probe_binary
        result = subprocess.run([str(probe), str(LAB.client_config), str(ARGS.binary),
                                 str(self.state), str(self.root), str(LAB.port), "unlisted_recovery"],
                                capture_output=True, text=True, timeout=40)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("UNLISTED_RECOVERY_OK", result.stdout)

    def test_editor_backend_full_workspace(self):
        self.root.joinpath("file").write_text("BASE\n")
        self.root.joinpath("large.txt").write_text("x" * (2 * 1024 * 1024 + 1))
        run("git", "init", "-q", str(self.root))
        run("git", "-C", str(self.root), "config", "user.email", "lab@example.invalid")
        run("git", "-C", str(self.root), "config", "user.name", "SSH Test")
        probe = ARGS.probe_binary
        result = subprocess.run([str(probe), str(LAB.client_config), str(ARGS.binary), str(self.state), str(self.root), str(LAB.port)], capture_output=True, text=True, timeout=90)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("EDITOR_REMOTE_OK", result.stdout)
        self.assertIn("ب🦀", self.root.joinpath("file").read_text())
        self.assertEqual(self.root.joinpath("scratch-saved.txt").read_text(), "SCRATCH_HOST_ONLY")
        self.assertFalse(LAB.sentinel.exists())

    def test_preview_and_workspace_reopen_preserve_host_recovery(self):
        self.root.joinpath("first.txt").write_text("first")
        self.root.joinpath("second.txt").write_text("second")
        self.root.joinpath("subfolder").mkdir()
        self.root.joinpath("link").symlink_to(self.root / "subfolder")
        probe = ARGS.probe_binary
        result = subprocess.run(
            [str(probe), str(LAB.client_config), str(ARGS.binary), str(self.state),
             str(self.root.resolve()), str(LAB.port), "reopen_workspace"],
            capture_output=True, text=True, timeout=45,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("WORKSPACE_REOPEN_OK", result.stdout)
        self.assertEqual(self.root.joinpath("first.txt").read_text(), "first")
        self.assertFalse(LAB.sentinel.exists())

    def test_language_servers_use_primary_session_and_stop_when_trust_is_revoked(self):
        self.root.joinpath("file").write_text("base")
        self.root.joinpath("main.rs").write_text("fo")
        self.root.joinpath("target.rs").write_text("😀 target\n")
        shutil.copyfile(ROOT / "crates/hedit-core/tests/support/fake_language_server.py",
                        self.root / "fake-language-server.py")
        self.primary_session_probe("language_servers", "LANGUAGE_SERVER_REMOTE_OK", timeout=90)
        self.assertEqual(self.root.joinpath("main.rs").read_text(), "fo")
        self.assertTrue(self.root.joinpath("fake-language-server.py").is_file())

    def test_refusing_last_tab_close_and_discard_preserves_documents(self):
        self.root.joinpath("file").write_text("base")
        for n in range(50):
            self.root.joinpath(f"shelf-{n}.txt").write_text("saved")
        probe = ARGS.probe_binary
        result = subprocess.run([str(probe), str(LAB.client_config), str(ARGS.binary),
                                 str(self.state), str(self.root), str(LAB.port), "last_tab_refusal"],
                                capture_output=True, text=True, timeout=90)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("LAST_TAB_REFUSAL_OK", result.stdout)
        self.assertEqual(self.root.joinpath("file").read_text(), "LAST_TAB_ALIVEbase")

    def test_busy_document_job_cannot_block_remote_checkpoint_on_ui_thread(self):
        self.run_editor_test("app::remote::tests::checkpoint_defers_remote_view_while_a_document_job_is_busy")

    def test_remote_undo_review_detects_conflicts_and_rechecks_at_apply(self):
        self.run_editor_test("app::workspace_undo::tests::remote_undo_review_detects_conflicts_and_rechecks_at_apply")

    def test_compare_with_host_disk_rechecks_actions_and_preserves_drafts(self):
        self.root.joinpath("file").write_text("original\n")
        self.run_editor_test("app::filesystem_operation_tests::compare_with_host_disk_rechecks_actions_and_preserves_drafts")

    def test_ssh_save_as_keeps_close_pending_until_saved_or_cancelled(self):
        self.run_editor_test("app::close_tests::ssh_save_as_keeps_close_pending_until_saved_or_cancelled")

    def test_ssh_notebook_cells_edit_save_and_undo_before_opening_json(self):
        self.notebook_fixture()
        self.run_editor_test("app::notebooks::tests::ssh_cells_edit_save_and_undo_before_opening_json")

    def test_ssh_restores_json_source_lazily_at_the_saved_page(self):
        self.notebook_fixture()
        self.run_editor_test("app::notebooks::tests::ssh_restores_json_source_lazily_at_the_saved_page")

    def test_ssh_reopens_shelved_edits_at_an_explicit_location(self):
        self.root.joinpath("file").write_text("original\nsecond\n")
        self.run_editor_test("app::opening::tests::ssh_reopens_shelved_edits_at_an_explicit_location")
        self.assertEqual(self.root.joinpath("file").read_text(), "original\nsecond\n")

    def test_remote_project_tasks_review_rerun_cancel_and_publish_problems(self):
        self.root.joinpath("nested/src").mkdir(parents=True)
        self.root.joinpath("nested/src/main.rs").write_text("fn main() {}\n")
        self.run_editor_test("app::build_panel::nested_root_tests::remote_project_tasks_review_rerun_cancel_and_publish_problems")

    def test_remote_builtin_build_starts_from_the_host_command_review(self):
        self.builtin_build_fixture()
        self.run_editor_test("app::build_panel::nested_root_tests::ssh_builtin_build_starts_from_the_host_command_review")

    def test_remote_project_task_cannot_start_without_execution_trust(self):
        wire = self.wire()
        epoch, _ = self.document(wire)
        raw = b'{"tasks":[{"name":"Check","shell_cmd":"printf ready"}]}'
        self.root.joinpath("demo.hedit-project").write_bytes(raw)
        wire.send(op="project_task_start", epoch=epoch, session=wire.session,
                  project=list(b"demo.hedit-project"), name="Check",
                  digest=list(hashlib.sha256(raw).digest()), file=None)
        self.assertEqual(wire.receive(), {"Err": "permission"})

    def test_remote_watch_refreshes_explorer_and_go_to_file_after_reconnect(self):
        self.root.joinpath("nested").mkdir()
        self.run_editor_test("app::project::tests::remote_watch_refreshes_explorer_and_go_to_file_after_reconnect")

    def test_remote_watch_is_fenced_and_reconciles_directories_created_after_subscription(self):
        wire = self.wire()
        epoch, _ = self.document(wire)

        def watch():
            return wire.call(op="changes", epoch=epoch, documents=[], watch=True)["watch"]

        wait_for(lambda: watch()["generation"] > 0)
        initial = watch()
        self.assertIn(initial["mode"], ("native", "polling"))
        other = self.wire()
        other.send(op="changes", epoch=epoch, documents=[], watch=True)
        self.assertEqual(other.receive(), {"Err": "fenced"})
        self.root.joinpath("later").mkdir()
        wait_for(lambda: watch()["generation"] > initial["generation"])
        added = watch()
        self.root.joinpath("later/nested.rs").write_text("hello")
        wait_for(lambda: watch()["generation"] > added["generation"])
        self.assertIsNone(wire.call(op="changes", epoch=epoch, documents=[], watch=False)["watch"])

    def test_remote_watch_falls_back_when_the_directory_budget_is_exceeded(self):
        for index in range(260):
            self.root.joinpath(f"dir-{index:03}").mkdir()
        wire = self.wire()
        epoch, _ = self.document(wire)

        def watch():
            return wire.call(op="changes", epoch=epoch, documents=[], watch=True)["watch"]

        wait_for(lambda: watch()["mode"] == "limited")
        generation = watch()["generation"]
        self.root.joinpath("dir-259/later.rs").write_text("hello")
        wait_for(lambda: watch()["generation"] > generation)

    def run_editor_test(self, name):
        artifacts = [json.loads(line) for line in ARGS.editor_test_artifacts.read_text().splitlines()]
        binaries = [row["executable"] for row in artifacts
                    if row.get("reason") == "compiler-artifact" and row.get("executable")
                    and row.get("profile", {}).get("test")
                    and row.get("target", {}).get("name") == "hedit"
                    and row["target"]["kind"] == ["bin"]]
        self.assertEqual(len(binaries), 1, "build editor tests with Cargo JSON artifacts first")
        fixture = dict(port=LAB.port, config=str(LAB.client_config), helper=str(ARGS.binary),
                       state=str(self.state), root=str(self.root))
        result = subprocess.run([binaries[0], "--ignored", "--exact",
            name,
            "--nocapture", "--test-threads=1"],
            env=dict(os.environ, HEDIT_REMOTE_TEST_CONFIG=json.dumps(fixture)),
            capture_output=True, text=True, timeout=40)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("1 passed", result.stdout)

    def test_live_commit_latency_distribution(self):
        self.worker()
        wire = self.wire()
        epoch, doc = self.document(wire, "")
        timings = []
        for sequence in range(1, 101):
            start = time.perf_counter()
            wire.call(**self.edit(wire, epoch, doc, sequence, "ب🦀"))
            timings.append((time.perf_counter()-start)*1000)
        timings.sort()
        print(f"\nLoopback durable RPC ms: p50={timings[49]:.2f} "
              f"p95={timings[94]:.2f} p99={timings[98]:.2f}", flush=True)
        self.assertEqual(self.text(wire, doc), "ب🦀"*100)
        self.assertLess(timings[98], 2000, "local commit stalled; inspect storage/transport")

    def test_managed_ssh_cold_and_warm_connection_timings(self):
        if os.geteuid() == 0:
            self.skipTest("managed SSH setup requires a non-root account")
        self.root.joinpath("file").write_text("base")
        for condition in ("cold", "warm"):
            print(f"\n{condition.capitalize()} {self.managed_ssh_probe()}", flush=True)
        self.verify_managed_ssh_upgrade()

    def managed_ssh_probe(self):
        result = subprocess.run(
            [str(ARGS.probe_binary), str(LAB.client_config), "", str(self.state),
             str(self.root), str(LAB.port), "managed_timings"],
            capture_output=True, text=True, timeout=60,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("Managed SSH ms:", result.stdout)
        return result.stdout.strip()

    def verify_managed_ssh_upgrade(self):
        version_line = run(str(ARGS.binary), "--version").stdout.decode().strip()
        setup_version = int(run(str(ARGS.binary), "--setup-version").stdout)
        version = version_line.split()[1]
        uname = os.uname()
        system = {"Linux": "linux", "Darwin": "macos"}[uname.sysname]
        arch = {"amd64": "x86_64", "arm64": "aarch64"}.get(uname.machine, uname.machine)
        helper = LAB.remote_home / f".local/share/hedit/remote/{version}/{system}-{arch}/hedit-remote"
        self.assertEqual(int(run(str(helper), "--setup-version").stdout), setup_version)
        # A warm worker can still be running the installed image. Replace its
        # directory entry just as SSH setup does, without writing to that inode.
        with tempfile.TemporaryDirectory(dir=helper.parent) as stage:
            replacement = Path(stage) / helper.name
            replacement.write_text(f"""#!/bin/sh
case "$1" in
    --version) printf '%s\\n' {shlex.quote(version_line)} ;;
    --setup-version) printf '%s\\n' {setup_version - 1} ;;
    *) exit 1 ;;
esac
""")
            replacement.chmod(0o700)
            replacement.replace(helper)
        self.assertEqual(int(run(str(helper), "--setup-version").stdout), setup_version - 1)
        self.managed_ssh_probe()
        self.assertEqual(int(run(str(helper), "--setup-version").stdout), setup_version)

    def test_warm_workspace_restore_and_durability_timings(self):
        self.root.joinpath("file").write_text("active document\n")
        shelf = b"line in a closed document\n"
        for index in range(50):
            self.root.joinpath(f"shelf-{index}.txt").write_bytes(shelf * 4096)
        result = subprocess.run(
            [str(ARGS.probe_binary), str(LAB.client_config), str(ARGS.binary), str(self.state),
             str(self.root), str(LAB.port), "warm_workspace_timings"],
            capture_output=True, text=True, timeout=120,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("Warm SSH workspace ms:", result.stdout)
        print(f"\n{result.stdout.strip()}", flush=True)

    def test_candidate_mixed_load_timings(self):
        if ARGS.test != "test_candidate_mixed_load_timings":
            self.skipTest("run explicitly to measure a candidate network profile")
        self.root.joinpath("file").write_text("active document\n")
        shelf = b"line in a closed document\n" * 4096
        for index in range(50):
            self.root.joinpath(f"shelf-{index}.txt").write_bytes(shelf)
        mixed = self.root / "mixed"
        mixed.mkdir()
        for index in range(18):
            mixed.joinpath(f"search-{index}.txt").write_text("remote_benchmark_needle\n" + "payload line\n" * 2450)
        result = subprocess.run(
            [str(ARGS.probe_binary), str(LAB.client_config), str(ARGS.binary), str(self.state),
             str(self.root), str(LAB.port), "mixed_workspace_timings"],
            capture_output=True, text=True, timeout=420,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(result.stdout.count("SSH mixed workload:"), 5)
        metrics = next(line for line in result.stdout.splitlines() if line.startswith("Warm SSH workspace ms:"))
        timings = {name: float(value) for name, value in (pair.split("=") for pair in metrics.split(": ")[1].split())}
        connections = (LAB.base / "sshd.log").read_text().count("Accepted publickey for ")
        print(f"\nSSH candidate profile: added_rtt_ms={ARGS.rtt_ms} bandwidth_mbps={ARGS.bandwidth_mbps or 'unlimited'} authentications={connections}\n{result.stdout.strip()}", flush=True)
        # Two connections seed the shelf, then each restore uses one for all tools.
        self.assertEqual(connections, 7)
        if ARGS.require_latency_budget:
            self.assertLessEqual(timings["after_hello_p95"], 1500, "first editable buffer after helper Hello")
            self.assertLessEqual(timings["durable_p95"], 350, "edit enqueue to host durability receipt")


def parse_args(arguments=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/debug/hedit-remote")
    parser.add_argument("--fault-binary", type=Path, required=True)
    parser.add_argument("--v079-binary", type=Path,
                        help="Released 0.7.9 SSH helper for the upgrade and rollback test")
    parser.add_argument("--probe-binary", type=Path,
                        default=ROOT / "target/debug/examples/remote_workspace_probe",
                        help="Production workspace probe executable")
    parser.add_argument("--editor-test-artifacts", type=Path,
                        default=ROOT / "target/remote-editor-tests.jsonl",
                        help="Cargo JSON artifacts for the editor test binary (built by make test-remote-live)")
    parser.add_argument("--test", help="Run one named LiveTests method")
    parser.add_argument("--rtt-ms", type=int, default=0, help="Fixed added RTT on loopback SSH")
    parser.add_argument("--bandwidth-mbps", type=int, default=0,
                        help="Independent bandwidth limit in each direction")
    parser.add_argument("--require-latency-budget", action="store_true",
                        help="Fail the candidate timing test if a release latency target is missed")
    parser.add_argument("--debug-server", action="store_true", help="Bounded diagnostics from the disposable server")
    parser.add_argument("--work-dir", type=Path,
                        default=os.environ.get("HEDIT_REMOTE_LIVE_DIR") or None,
                        help="Fixture parent on a supported local filesystem (env: HEDIT_REMOTE_LIVE_DIR; default: target/rl)")
    args = parser.parse_args(arguments)
    if not 0 <= args.rtt_ms <= 1000 or not 0 <= args.bandwidth_mbps <= 1000:
        parser.error("choose RTT and bandwidth values from 0 to 1000")
    return args


def main():
    global ARGS, LAB
    ARGS = parse_args()
    ARGS.binary = ARGS.binary.resolve(strict=True)
    ARGS.fault_binary = ARGS.fault_binary.resolve(strict=True)
    if ARGS.v079_binary is not None:
        ARGS.v079_binary = ARGS.v079_binary.resolve(strict=True)
    ARGS.probe_binary = ARGS.probe_binary.resolve()
    LAB = Lab()
    try:
        LAB.start()
        suite = (unittest.TestSuite([LiveTests(ARGS.test)]) if ARGS.test else
                 unittest.defaultTestLoader.loadTestsFromTestCase(LiveTests))
        result = unittest.TextTestRunner(verbosity=2).run(suite)
        if not result.wasSuccessful():
            print("Isolated sshd diagnostics:", (LAB.base / "sshd.log").read_text()[-4096:])
        return 0 if result.wasSuccessful() else 1
    except ValueError as error:
        print(f"Cannot prepare isolated SSH fixture: {error}", file=sys.stderr)
        return 2
    finally:
        LAB.close()


if __name__ == "__main__":
    raise SystemExit(main())
