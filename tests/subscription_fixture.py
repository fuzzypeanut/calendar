"""Serve a synthetic HTTPS feed on the existing test authority namespace."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import ssl
import time


# One byte more than Calendar accepts.
LARGE = 240 * 1024 + 1


class Feed(BaseHTTPRequestHandler):
    def do_GET(self):
        print("GET", time.time(), flush=True)
        if self.path in ("/calendar.ics", "/slow.ics"):
            content = Path("/fixture/subscription.ics").read_bytes()
            self.send_response(200)
            self.send_header("Content-Type", "text/calendar")
            self.send_header("Content-Length", str(len(content)))
            self.end_headers()
            if self.path == "/slow.ics":
                self.wfile.write(content[:20])
                time.sleep(9)
                content = content[20:]
            self.wfile.write(content)
        elif self.path in ("/large.ics", "/endless.ics"):
            # Too large: one says so in advance, the other never says when it ends.
            size = LARGE if self.path == "/large.ics" else 64 * 1024 * 1024
            self.send_response(200)
            self.send_header("Content-Type", "text/calendar")
            if size == LARGE:
                self.send_header("Content-Length", str(size))
            self.end_headers()
            block = Path("/fixture/subscription.ics").read_bytes() + b"\r\n" * 4096
            sent = 0
            try:
                while sent < size:
                    self.wfile.write(block[:size - sent])
                    sent += len(block[:size - sent])
                    block = b"\r\n" * 4096
            except OSError:
                pass
            print("SENT", self.path, sent, flush=True)
        elif self.path == "/held.ics":
            # Never ends by itself. The test reads HELD in the log and then ends the owner's access.
            self.send_response(200)
            self.send_header("Content-Type", "text/calendar")
            self.end_headers()
            self.wfile.write(Path("/fixture/subscription.ics").read_bytes()[:20])
            print("HELD", flush=True)
            time.sleep(60)
        elif self.path == "/stalled.ics":
            # Something arrives every 2 seconds, but the whole takes longer than the 12 seconds that Calendar waits.
            content = Path("/fixture/subscription.ics").read_bytes()
            self.send_response(200)
            self.send_header("Content-Type", "text/calendar")
            self.send_header("Content-Length", str(len(content)))
            self.end_headers()
            try:
                for start in range(0, len(content), 20):
                    self.wfile.write(content[start:start + 20])
                    time.sleep(2)
            except OSError:
                pass
        elif self.path == "/redirect":
            self.send_response(302)
            self.send_header("Location", "https://unapproved.test/calendar.ics")
            self.end_headers()
        else:
            self.send_error(404)


server = ThreadingHTTPServer(("0.0.0.0", 10443), Feed)
tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
tls.load_cert_chain("/fixture/tls.crt", "/fixture/tls.key")
server.socket = tls.wrap_socket(server.socket, server_side=True)
server.serve_forever()
