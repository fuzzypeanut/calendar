"""Serve a synthetic HTTPS feed on the existing test authority namespace."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import ssl
import time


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
