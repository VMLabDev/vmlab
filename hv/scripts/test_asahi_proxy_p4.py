"""Exercise the P4 transport without m1n1 or a hypervisor."""

import runpy
import socket
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch


proxy = runpy.run_path(str(Path(__file__).with_name("asahi-proxy-p4.py")))
SocketDevice = proxy["SocketDevice"]
ProxyTransportError = proxy["ProxyTransportError"]


class ProxyTransportTest(unittest.TestCase):
    def setUp(self):
        directory = self.enterContext(tempfile.TemporaryDirectory())
        listener = self.enterContext(socket.socket(socket.AF_UNIX, socket.SOCK_STREAM))
        path = str(Path(directory) / "serial.sock")
        listener.bind(path)
        listener.listen()
        self.device = SocketDevice(path)
        self.addCleanup(self.device.close)
        self.peer, _ = listener.accept()
        self.addCleanup(self.peer.close)

    def test_closed_peer_reports_pending_request_and_short_read(self):
        self.device.begin_request("memory read")
        self.peer.sendall(b"x")
        self.peer.shutdown(socket.SHUT_WR)

        with self.assertRaisesRegex(
            ProxyTransportError, r"memory read: serial peer closed while reading \(1/4 bytes\)"
        ):
            self.device.read(4)

    def test_silent_peer_exhausts_cpu_budget(self):
        with (
            patch.object(self.device, "cpu_seconds", side_effect=[5, 5, 125]),
            patch("time.monotonic", side_effect=[0, 1, 2]),
        ):
            self.device.begin_request("proxy opcode 0x42")
            # The connected peer sends nothing, so recv reaches its polling
            # timeout. The sampled CPU time makes the next poll fail.
            with self.assertRaisesRegex(
                ProxyTransportError, "proxy opcode 0x42: no complete reply after .* CPU time"
            ):
                self.device.read()

    def test_silent_idle_peer_hits_elapsed_backstop(self):
        with (
            patch.object(self.device, "cpu_seconds", return_value=5),
            patch("time.monotonic", side_effect=[0, 1, proxy["WALL_BACKSTOP"]]),
        ):
            self.device.begin_request("UART NOP")
            with self.assertRaisesRegex(
                ProxyTransportError, "UART NOP: no complete reply after .* elapsed"
            ):
                self.device.read()

    def test_exited_process_with_open_socket(self):
        self.device.begin_request("UART NOP")
        self.device.stat = self.device.stat.with_name("missing-stat")
        with patch("time.monotonic", return_value=self.device.next_cpu_check):
            with self.assertRaisesRegex(ProxyTransportError, "UART NOP: vmlab-hv exited"):
                self.device.read()
