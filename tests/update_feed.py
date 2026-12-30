"""Pretends to be GitHub with a newer version: update_feed.py <port> <installer> <version>"""
import hashlib, http.server, json, sys

port, setup, version = int(sys.argv[1]), open(sys.argv[2], "rb").read(), sys.argv[3]
latest = json.dumps({"tag_name": f"v{version}", "assets": [{
    "name": "Zipwell-Setup.exe", "digest": "sha256:" + hashlib.sha256(setup).hexdigest(),
    "browser_download_url": f"http://127.0.0.1:{port}/Zipwell-Setup.exe"}]}).encode()


class Feed(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = latest if self.path == "/latest" else setup
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


http.server.ThreadingHTTPServer(("127.0.0.1", port), Feed).serve_forever()
