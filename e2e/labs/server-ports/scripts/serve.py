"""What the guest answers on its ports.

TCP 8080 to 8086: a line `get <bytes>` gets so many bytes, `put <bytes>` takes so
many and answers with their count, and all else comes back until the other side
ends. UDP 8081: each datagram comes back.
"""

import socket
import socketserver
import threading

PIECE = bytes(1 << 20)


class Tcp(socketserver.StreamRequestHandler):
    def handle(self):
        line = self.rfile.readline()
        word, _, count = line.decode(errors="replace").partition(" ")
        if word == "get":
            left = int(count)
            while left:
                left -= self.connection.send(PIECE[:left])
        elif word == "put":
            left = int(count)
            while left and (piece := self.rfile.read1(min(left, 1 << 20))):
                left -= len(piece)
            self.wfile.write(b"%d\n" % (int(count) - left))
        else:
            while line:
                self.wfile.write(line)
                line = self.rfile.readline()


class Server(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True
    request_queue_size = 256


for port in range(8080, 8087):
    threading.Thread(target=Server(("", port), Tcp).serve_forever).start()
udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
udp.bind(("", 8081))
while True:
    data, peer = udp.recvfrom(65535)
    udp.sendto(data, peer)
