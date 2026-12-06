"""Loopback-only TCP shaping for the disposable SSH performance fixture."""

from queue import Empty, Full, Queue
import socket
from socketserver import BaseRequestHandler, ThreadingTCPServer
from threading import Event, Thread
import time


class Relay(BaseRequestHandler):
    def handle(self):
        with socket.create_connection(('127.0.0.1', self.server.upstream), timeout=5) as upstream:
            downstream = self.request
            for stream in (upstream, downstream):
                stream.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                stream.settimeout(1)
            stopped = self.server.stopped

            def transfer(source, destination):
                pending = Queue(maxsize=64)
                finished = Event()

                def receive():
                    while not stopped.is_set() and not finished.is_set():
                        try:
                            payload = source.recv(16 * 1024)
                        except TimeoutError:
                            continue
                        except OSError:
                            payload = b''
                        arrival = time.monotonic() + self.server.one_way
                        while not stopped.is_set() and not finished.is_set():
                            try:
                                pending.put((arrival, payload), timeout=0.1)
                                break
                            except Full:
                                continue
                        if not payload:
                            break

                Thread(target=receive, daemon=True).start()
                available_at = time.monotonic()
                try:
                    while not stopped.is_set():
                        try:
                            arrival, payload = pending.get(timeout=0.1)
                        except Empty:
                            continue
                        rate = self.server.bytes_per_second
                        duration = len(payload) / rate if rate else 0
                        deadline = max(arrival, available_at) + duration
                        if stopped.wait(max(0, deadline - time.monotonic())) or not payload:
                            break
                        destination.sendall(payload)
                        available_at = time.monotonic()
                except OSError:
                    pass
                finally:
                    finished.set()
                    try:
                        destination.shutdown(socket.SHUT_WR)
                    except OSError:
                        pass

            sender = Thread(target=transfer, args=(downstream, upstream), daemon=True)
            sender.start()
            transfer(upstream, downstream)
            sender.join(timeout=2)


class LoopbackShaper(ThreadingTCPServer):
    daemon_threads = True

    def __init__(self, upstream, rtt_ms, mbps):
        super().__init__(('127.0.0.1', 0), Relay)
        self.upstream = upstream
        self.one_way = rtt_ms / 2000
        self.bytes_per_second = mbps * 125_000
        self.stopped = Event()
        self.worker = Thread(target=self.serve_forever, kwargs={'poll_interval': 0.1}, daemon=True)
        self.worker.start()

    def close(self):
        self.stopped.set()
        self.shutdown()
        self.worker.join()
        self.server_close()
