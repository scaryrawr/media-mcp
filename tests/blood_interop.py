"""Hermetic compiled-server tests; complements tests/e2e.py.

Run: python3 tests/blood_interop.py --server build/media-mcp
Only Python's standard library is needed. No media backend is used. Server
processes run with an empty PATH to prove HTTP never invokes an external tool.
"""

import argparse
import base64
import email.parser
import email.policy
import http.server
import json
import queue
import ssl
import struct
import subprocess
import tempfile
import threading
import unittest
import zlib
from pathlib import Path


def png(width=2, height=1):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    raw = (b"\x00" + b"\xff\x00\x00\x00" * width) * height
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")


PNG = png()
AUDIO = b"RIFF\x00\x00\x00\x00WAVE\x00\xff"
SELF_SIGNED_CERT = """-----BEGIN CERTIFICATE-----
MIIC+zCCAeOgAwIBAgIUR9n06vvhLuSK2nmC9zJfSGGALvgwDQYJKoZIhvcNAQEL
BQAwFDESMBAGA1UEAwwJMTI3LjAuMC4xMCAXDTI3MDEwMjE1Mzg0M1oYDzIxMjYx
MjA5MTUzODQzWjAUMRIwEAYDVQQDDAkxMjcuMC4wLjEwggEiMA0GCSqGSIb3DQEB
AQUAA4IBDwAwggEKAoIBAQC9ZA9bgIr9KsjNa7g2q7iSBMyEPh3wCuq3moGGHOfT
boZzn7Ga2eoWGPc9elnf9y7oq5W9ycA28ubdJ5FR1M/FkkJNEVdficRxqlwIf1d9
2aaxlEMFHrRcxECUXUvsssTqLGvGKog5AcdMsXt9/pqkAMT/Yjhoz4hQ778+H6MG
fm1L+OHa83qlvGSBMxSpKo/ug7V90c5yqQiaGcCX7GhNcZc5EkQ91b7mGOjPJLlA
MqKFbKfiIrbIJUZ8V8+3G4GiZBK28lhzp2BuT7HsySpOLI0gVJsN7aiLvmTQee3y
EsZ9uhaLIfnSkx0TmUE2uKLFt7RHtnuKbL2hZXDwWwoHAgMBAAGjQzBBMB0GA1Ud
DgQWBBQ5HKjo2Gz8dLYEG9diV92GxhHDkjAPBgNVHRMBAf8EBTADAQH/MA8GA1Ud
EQQIMAaHBH8AAAEwDQYJKoZIhvcNAQELBQADggEBAHQegLW9zsxHnAqz9Gk10cIX
uypFZfOLMFdkMm5QYLrSODJQKWKXk8IhzbuGrDnbgU4ZtaxhrjmVVN3CslDG8sHe
reerTKXoLL+hygiQfbOAsYSawSqE+YGYyt75YU4vGpJdJhHGWyYXaUAiGlXThQ0y
qdEWYz/3swMnUAORXysYai8KEZ3vSMQO9tcQNsl6sAuM/iJMdOAWHkubELnn/pPB
g9gpVILMzEkmov26BO9AmZBGampAGZmKzVFzdY7/63SH/nmclpLSeyFhDx+La0Va
o/lxfwTgjAqtKicLAgR/5AUoP9gg8xwb6k6KZhCbdSosKfo35FJH8p7Z8O01feg=
-----END CERTIFICATE-----
"""
SELF_SIGNED_KEY = """-----BEGIN PRIVATE KEY-----
MIIEvwIBADANBgkqhkiG9w0BAQEFAASCBKkwggSlAgEAAoIBAQC9ZA9bgIr9KsjN
a7g2q7iSBMyEPh3wCuq3moGGHOfTboZzn7Ga2eoWGPc9elnf9y7oq5W9ycA28ubd
J5FR1M/FkkJNEVdficRxqlwIf1d92aaxlEMFHrRcxECUXUvsssTqLGvGKog5AcdM
sXt9/pqkAMT/Yjhoz4hQ778+H6MGfm1L+OHa83qlvGSBMxSpKo/ug7V90c5yqQia
GcCX7GhNcZc5EkQ91b7mGOjPJLlAMqKFbKfiIrbIJUZ8V8+3G4GiZBK28lhzp2Bu
T7HsySpOLI0gVJsN7aiLvmTQee3yEsZ9uhaLIfnSkx0TmUE2uKLFt7RHtnuKbL2h
ZXDwWwoHAgMBAAECggEAIPA0E4/pnFpCjid75FY9RXf8Mcuz3Tmo1MHUYQTJ9OW2
EInnk6zun2U8Kr8Kvn7485JT+qwJ+ASKzk/BYGAIuq3TRiAL+Bu3xKUCWJ/9EXA3
I49LkKpkZ/Xh3WvUdpgo0ylinRZslq2OgfIkLieHsZpIqLnmYaQmax0nP6C0873g
jJUw8KQjkwWI3bn87IncGJ9rLlLT0VSW+O9XoxDsVCvn9vVUaij9uOzOmIgZ09lu
7SHSJeSR/TbewR5gbta9cuZ3Q8BjbtNRlgucicn2t+qriq2I9Bof7dwK/khvrqpx
YJokjAP6x3DLPPe7zG0JcHF3FXM0t2pw2d7UEYdOsQKBgQDmfYYiPRHF08Tf+xQZ
lg3qSEA/n4I0EtqR8svW7CWKXxEoJXTO7kn1RnJRQtxvhg3xqXxKSEDeHKd+oeN2
JsrHrf8KknaH1n3+CFTJ67V5HzkxxbZPHp4S5uDPo5FsIbRZbb+QmjUvwdXGw/zB
+DppDSe/tbX6hSA1MNkTsjUt1QKBgQDSWhDg0QWAu01c1MHNPog3cxC//hG+qotk
ETgRmInVgaolEt4FyRGEfk7fqOGAqmSYRm2HhJ5sgck/S9o9JZqGFHg1gcpmCTkB
4RRRZn7QuFSIBO5xRYiK6I+VCIkkcfGg4Ha/HvTP6wQpN2wlT3RBl/mSwjHeFNC6
HUYFR/RaawKBgQCySOPpNf26XO0LJ4ZLqEMJNmvkCrjHGNJSVFER5MXA+3ok6Jwq
uC0i+SPR8XrbFQFSLXxDZRIv/FAe5pAwQx9VRyRhBBuFRQdd6QnUymsrzlgKRNmY
56D0E/xPAEGrN4LuLbMg4fdEApYeUlj/nMdpnNBjPOYPaswX+Lngv1bdJQKBgQCU
bYEjYdpkL8YzDt2BmfI8TjEviHO0+lpJTe0mXWBFC62nY1zO8EYwG4BEScJ1K8a3
vFplGatAHYSH6Vohc3tJyP/Zoa/TuAZF0TCpD43EcY0UPYaS3uGuQtOt8cvzr4M0
Za7kxU8xtz/EZZsl6J67+iTc7bKKZl2yNh3GdDNz6QKBgQCwU7Acmwa7zk/OfJ9E
YM53Tg7y4dOvMaVZXbb406aI0Hx3WCHzIyybhg9I3KojPRPd5zceELiSvnVVYUcf
v13T59qQzdAd5N4vgt33j6mK+zTWV9FLS8AQIpzbYrVjhUUn7kRdFdVSvT6YRuVu
mTm/z5lmvdP8clYUC3nUDt0gfQ==
-----END PRIVATE KEY-----
"""
META = {"io.modelcontextprotocol/protocolVersion": "2026-07-28", "io.modelcontextprotocol/clientCapabilities": {}}
SERVER = None


class QuietHTTPServer(http.server.ThreadingHTTPServer):
    def handle_error(self, _request, _client_address):
        pass


class Backend(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def reply(self, body, mime="application/json", status=200):
        if isinstance(body, (dict, list)):
            body = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        try:
            self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError):
            pass

    def do_GET(self):
        self.server.requests.put((self.path, dict(self.headers), None))
        self.reply(PNG, "image/webp; charset=binary")

    def do_POST(self):
        raw = self.rfile.read(int(self.headers["Content-Length"]))
        if self.headers["Content-Type"].startswith("multipart/"):
            message = email.parser.BytesParser(policy=email.policy.default).parsebytes(
                f"Content-Type: {self.headers['Content-Type']}\r\n\r\n".encode() + raw
            )
            body = [(part.get_param("name", header="content-disposition"), part.get_filename(), part.get_payload(decode=True)) for part in message.iter_parts()]
            model = next(data.decode() for name, _, data in body if name == "model")
        else:
            body = json.loads(raw)
            model = body["model"]
        self.server.requests.put((self.path, dict(self.headers), body))
        if model != "wait-body":
            self.server.started.set()
        if self.path.startswith("/redirect/"):
            self.send_response(307)
            self.send_header("Location", self.server.redirect_to)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if model == "wait":
            self.server.release.wait(5)
        if model == "wait-body":
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", "100")
            self.end_headers()
            self.wfile.flush()
            self.server.started.set()
            self.server.release.wait(5)
            return
        if model == "http-error":
            self.reply({"error": {"message": "fixture error"}}, status=500)
        elif model == "json-error":
            self.reply({"error": {"message": "fixture error"}})
        elif model == "invalid-json":
            self.reply(b"not json")
        elif self.path in ("/v1/images/generations", "/v1/images/edits"):
            if model == "url":
                self.reply({"data": [{"url": f"http://127.0.0.1:{self.server.server_port}/download"}]})
            elif model == "invalid-base64":
                self.reply({"data": [{"b64_json": "!!!"}]})
            elif model == "no-data":
                self.reply({"data": []})
            else:
                count = body.get("n", 1) if isinstance(body, dict) else int(next(data for name, _, data in body if name == "n"))
                self.reply({"data": [{"b64_json": base64.b64encode(PNG).decode()} for _ in range(count)]})
        elif self.path == "/v1/audio/speech":
            self.reply(b"" if model == "empty" else AUDIO, "audio/x-wav; rate=24000")
        elif self.path == "/v1/audio/transcriptions":
            self.reply({"text": "hello world", "language": "en", "duration": 1.5, "segments": [
                {"text": " hello ", "start": 0, "end": 0.7, "extra": [1]}, {"text": "world", "speaker": 2}, {"text": " "}, None
            ]})
        elif self.path == "/v1/chat/completions":
            text = "<svg><path></svg>" if model == "bad-svg" else 'prose <svg xmlns="http://www.w3.org/2000/svg"><path d="M0 0h1v1z"/></svg> trailing'
            self.reply({"choices": [{"message": {"content": [{"type": "text", "text": text}]}}]})
        else:
            self.reply({"detail": "unknown endpoint"}, status=404)


class Session:
    def __init__(self, cwd, env=None, modern=False, binary=None, capabilities=None):
        self.modern = modern
        self.capabilities = capabilities
        self.process = subprocess.Popen([str(binary or SERVER)], cwd=cwd, env={"PATH": "", **(env or {})},
                                        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        self.messages = queue.Queue()
        self.next_id = 0

        def read():
            try:
                for line in self.process.stdout:
                    self.messages.put(json.loads(line))
            except (OSError, ValueError) as error:
                self.messages.put(error)
            self.messages.put(EOFError("server closed stdout"))

        self.reader = threading.Thread(target=read, daemon=True)
        self.reader.start()

    def send(self, method, params=None, request=True):
        message = {"jsonrpc": "2.0", "method": method}
        if request:
            self.next_id += 1
            message["id"] = self.next_id
        if params is not None:
            message["params"] = dict(params)
            if self.modern:
                meta = dict(META)
                if self.capabilities is not None:
                    meta["io.modelcontextprotocol/clientCapabilities"] = self.capabilities
                message["params"]["_meta"] = meta
        self.process.stdin.write(json.dumps(message, ensure_ascii=False).encode() + b"\n")
        self.process.stdin.flush()
        return message.get("id")

    def receive(self, request_id, timeout=10):
        message = self.messages.get(timeout=timeout)
        if isinstance(message, Exception):
            raise message
        if message.get("id") != request_id:
            raise AssertionError(f"unexpected response: {message}")
        return message

    def request(self, method, params):
        return self.receive(self.send(method, params))

    def initialize(self):
        if self.modern:
            response = self.request("server/discover", {})
        else:
            response = self.request("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "interop", "version": "1"}})
            assert response["result"]["protocolVersion"] == "2025-06-18", response
            self.send("notifications/initialized", request=False)
        assert "error" not in response, response

    def call(self, name, args):
        response = self.request("tools/call", {"name": name, "arguments": args})
        assert "error" not in response, response
        assert not response["result"].get("isError", False), response
        return json.loads(response["result"]["content"][0]["text"])

    def close(self):
        if not self.process.stdin.closed:
            self.process.stdin.close()
        try:
            self.process.wait(timeout=3)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()
            raise AssertionError("server did not stop at EOF")
        stderr = self.process.stderr.read().decode()
        self.process.stdout.close()
        self.process.stderr.close()
        self.reader.join(timeout=1)
        if self.process.returncode:
            raise AssertionError(f"server exited {self.process.returncode}: {stderr}")


class Interop(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="media-mcp-interop-")
        self.cwd = Path(self.temp.name)
        self.backend = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Backend)
        self.backend.daemon_threads = True
        self.backend.requests = queue.Queue()
        self.backend.started = threading.Event()
        self.backend.release = threading.Event()
        self.backend_thread = threading.Thread(target=self.backend.serve_forever, daemon=True)
        self.backend_thread.start()
        self.sessions = []

    def tearDown(self):
        self.backend.release.set()
        try:
            for session in self.sessions:
                session.close()
        finally:
            self.backend.shutdown()
            self.backend.server_close()
            self.backend_thread.join()
            self.temp.cleanup()

    def session(self, modern=False, **env):
        config = {"BASE_URL": f"http://127.0.0.1:{self.backend.server_port}/v1/", "API_KEY": " token ", "HOME": str(self.cwd),
                  "TMPDIR": str(self.cwd), "IMAGE_MODEL": "image", "TTS_MODEL": "tts", "STT_MODEL": "stt", "SVG_MODEL": "svg", **env}
        session = Session(self.cwd, config, modern)
        self.sessions.append(session)
        session.initialize()
        return session

    def backend_request(self, endpoint):
        path, headers, body = self.backend.requests.get(timeout=2)
        self.assertEqual(path, endpoint)
        self.assertEqual(headers.get("Authorization"), "Bearer token")
        return body

    def test_generate_edit_speech_transcription_svg(self):
        for modern in (False, True):
            with self.subTest(modern=modern):
                session = self.session(modern)
                generated = session.call("generate_image", {"prompt": "猫", "n": 2, "output_path": "~/nested/out.png"})
                self.assertEqual(generated["size"], "1024x1024")
                self.assertEqual([Path(path).name for path in generated["images"]], ["out_1.png", "out_2.png"])
                for path in generated["images"]:
                    self.assertTrue(Path(path).is_absolute())
                    self.assertEqual(Path(path).read_bytes(), PNG)
                body = self.backend_request("/v1/images/generations")
                self.assertEqual(body, {"model": "image", "prompt": "猫", "n": 2, "size": "1024x1024", "response_format": "b64_json"})
                source = self.cwd / "source.png"
                source.write_bytes(PNG)
                edited = session.call("edit_image", {"prompt": "blue", "images": [str(source), str(source)]})
                self.assertIsNone(edited["size"])
                self.assertEqual(Path(edited["images"][0]).read_bytes(), PNG)
                parts = self.backend_request("/v1/images/edits")
                self.assertEqual([data for name, _, data in parts if name == "image[]"], [PNG, PNG])
                self.assertNotIn("size", [name for name, _, _ in parts])
                reference = self.cwd / "reference.wav"
                reference.write_bytes(AUDIO)
                speech = session.call("generate_speech", {"text": "hello", "voice": " coral ", "instructions": " cheerful ",
                    "reference_audio": {"path": str(reference), "transcript": " hello "}})
                self.assertTrue(speech["audio"].endswith(".wav"))
                self.assertEqual(Path(speech["audio"]).read_bytes(), AUDIO)
                body = self.backend_request("/v1/audio/speech")
                self.assertEqual(body["ref_audio"], base64.b64encode(AUDIO).decode())
                self.assertEqual(body["ref_text"], "hello")
                self.assertEqual(body["voice"], "coral")
                self.assertEqual(body["instructions"], "cheerful")
                transcript = session.call("transcribe_audio", {"audio_path": str(reference), "language": " en ", "prompt": " names "})
                self.assertEqual(transcript["text"], "hello world")
                self.assertEqual(transcript["duration_seconds"], 1.5)
                self.assertEqual(len(transcript["segments"]), 2)
                self.assertEqual(transcript["segments"][1]["speaker"], "2")
                self.assertIsNone(transcript["segments"][1]["start_seconds"])
                parts = self.backend_request("/v1/audio/transcriptions")
                self.assertEqual(next(data for name, _, data in parts if name == "file"), AUDIO)
                self.assertEqual(next(data for name, _, data in parts if name == "response_format"), b"verbose_json")
                svg = session.call("image_to_svg", {"image_path": str(source)})
                self.assertIsNone(svg["temperature"])
                self.assertTrue(Path(svg["svg"]).read_text().startswith("<svg "))
                body = self.backend_request("/v1/chat/completions")
                self.assertEqual(body["max_tokens"], 30000)
                self.assertEqual(body["temperature"], 0)
                content = body["messages"][0]["content"]
                self.assertEqual(content[1]["text"], "<image> SVG:")
                prepared = base64.b64decode(content[0]["image_url"]["url"].split(",", 1)[1])
                self.assertEqual(struct.unpack(">II", prepared[16:24]), (2048, 2048))
                self.assertEqual(source.read_bytes(), PNG)
                self.assertEqual(list(self.cwd.glob("media-mcp-http*")), [])

    def test_url_download_does_not_forward_bearer(self):
        session = self.session(IMAGE_MODEL="url")
        result = session.call("generate_image", {"prompt": "download"})
        self.backend_request("/v1/images/generations")
        path, headers, _ = self.backend.requests.get(timeout=2)
        self.assertEqual(path, "/download")
        self.assertNotIn("Authorization", headers)
        self.assertTrue(result["images"][0].endswith(".webp"))
        self.assertEqual(Path(result["images"][0]).read_bytes(), PNG)

    def test_invalid_arguments_do_not_contact_backend(self):
        session = self.session()
        cases = [("generate_image", {"prompt": "x", "n": 0}), ("generate_image", {"prompt": "x", "n": 5}),
                 ("edit_image", {"prompt": "x", "images": []}), ("edit_image", {"prompt": "x", "images": ["missing"]}),
                 ("generate_speech", {"text": " "}), ("generate_speech", {"text": "x", "reference_audio": {"path": "missing"}}),
                 ("transcribe_audio", {"audio_path": " "}), ("image_to_svg", {"image_path": "missing", "temperature": 3}),
                 ("unknown", {})]
        for name, args in cases:
            with self.subTest(name=name, args=args):
                reply = session.request("tools/call", {"name": name, "arguments": args})
                self.assertTrue("error" in reply or reply["result"].get("isError"), reply)
        self.assertTrue(self.backend.requests.empty())

    def test_upstream_failures_do_not_write_output(self):
        source = self.cwd / "source.png"
        source.write_bytes(PNG)
        cases = [("generate_image", "IMAGE_MODEL", model, {"prompt": "x"}) for model in ("http-error", "json-error", "invalid-json", "invalid-base64", "no-data")]
        cases += [("generate_speech", "TTS_MODEL", model, {"text": "x"}) for model in ("empty", "json-error")]
        cases += [("image_to_svg", "SVG_MODEL", "bad-svg", {"image_path": str(source)})]
        for tool, variable, model, args in cases:
            with self.subTest(model=model, tool=tool):
                session = self.session(**{variable: model})
                output = self.cwd / f"failed-{tool}-{model}"
                reply = session.request("tools/call", {"name": tool, "arguments": {**args, "output_path": str(output)}})
                self.assertTrue("error" in reply or reply["result"].get("isError"), reply)
                self.assertFalse(output.exists())
                self.assertEqual(list(self.cwd.glob("media-mcp-http*")), [])

    def test_cancellation_interrupts_http_and_keeps_server_usable(self):
        for modern, model in ((False, "wait"), (True, "wait"), (False, "wait-body"), (True, "wait-body")):
            with self.subTest(modern=modern, model=model):
                self.backend.started.clear()
                session = self.session(modern, IMAGE_MODEL=model)
                output = self.cwd / f"cancelled-{modern}.png"
                request_id = session.send("tools/call", {"name": "generate_image", "arguments": {"prompt": "wait", "output_path": str(output)}})
                self.assertTrue(self.backend.started.wait(2), "backend was not contacted")
                session.send("notifications/cancelled", {"requestId": request_id}, request=False)
                next_id = session.send("tools/list", {})
                response = session.receive(next_id, timeout=2)
                self.assertIn("tools", response["result"])
                self.assertFalse(output.exists())
                self.assertEqual(list(self.cwd.glob("media-mcp-http*")), [])

    def test_dotenv_precedence_and_ping(self):
        (self.cwd / ".env").write_text('IMAGE_MODEL="from-file"\nTTS_MODEL=file-tts\nSTT_MODEL=file-stt\nSVG_MODEL=file-svg\n')
        session = Session(self.cwd, {"TTS_MODEL": " ", "STT_MODEL": " ", "SVG_MODEL": " "})
        self.sessions.append(session)
        session.initialize()
        names = [tool["name"] for tool in session.request("tools/list", {})["result"]["tools"]]
        self.assertEqual(names, ["edit_image", "generate_image"])
        self.assertEqual(session.request("ping", {})["result"], {})

    def test_fragmented_unicode_and_crlf(self):
        session = self.session()
        session.next_id += 1
        request = json.dumps({"jsonrpc": "2.0", "id": session.next_id, "method": "tools/list", "params": {}, "extra": "猫"}, ensure_ascii=False).encode() + b"\r\n"
        for byte in request:
            session.process.stdin.write(bytes([byte]))
            session.process.stdin.flush()
        self.assertEqual(len(session.receive(session.next_id)["result"]["tools"]), 5)

    def test_legacy_progress_metadata_is_preserved(self):
        session = self.session()
        response = session.request("tools/list", {"_meta": {"progressToken": "progress"}})
        self.assertEqual(len(response["result"]["tools"]), 5)

    def test_modern_missing_or_unsupported_metadata_is_rejected(self):
        session = self.session(modern=True)
        for params in ({}, {"_meta": {**META, "io.modelcontextprotocol/protocolVersion": "unsupported"}}):
            session.next_id += 1
            message = {"jsonrpc": "2.0", "id": session.next_id, "method": "tools/list", "params": params}
            session.process.stdin.write(json.dumps(message).encode() + b"\n")
            session.process.stdin.flush()
            response = session.receive(session.next_id)
            self.assertIn("error", response)

    def test_eof_and_invalid_framing(self):
        env = {"PATH": ""}
        cases = [(b"", 0), (b'{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}', 1),
                 (b"x" * (1_048_576 + 1) + b"\n", 1)]
        for data, status in cases:
            with self.subTest(size=len(data)):
                result = subprocess.run([str(SERVER)], check=False, input=data, capture_output=True, env=env, cwd=self.cwd, timeout=3)
                self.assertEqual(result.returncode, status, result.stderr.decode())
                self.assertEqual(result.stdout, b"")

    def test_same_origin_redirect_preserves_post_body_and_auth(self):
        self.backend.redirect_to = "/v1/images/generations"
        session = self.session(BASE_URL=f"http://127.0.0.1:{self.backend.server_port}/redirect/v1")
        result = session.call("generate_image", {"prompt": "redirect"})
        first = self.backend_request("/redirect/v1/images/generations")
        second = self.backend_request("/v1/images/generations")
        self.assertEqual(first, second)
        self.assertEqual(Path(result["images"][0]).read_bytes(), PNG)

    def test_cross_origin_redirect_strips_bearer(self):
        destination = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Backend)
        destination.daemon_threads = True
        destination.requests = queue.Queue()
        destination.started = threading.Event()
        destination.release = threading.Event()
        thread = threading.Thread(target=destination.serve_forever, daemon=True)
        thread.start()
        try:
            self.backend.redirect_to = f"http://127.0.0.1:{destination.server_port}/v1/images/generations"
            session = self.session(BASE_URL=f"http://127.0.0.1:{self.backend.server_port}/redirect/v1")
            result = session.call("generate_image", {"prompt": "redirect"})
            first = self.backend_request("/redirect/v1/images/generations")
            path, headers, body = destination.requests.get(timeout=2)
            self.assertEqual(path, "/v1/images/generations")
            self.assertEqual(first, body)
            self.assertNotIn("Authorization", headers)
            self.assertEqual(Path(result["images"][0]).read_bytes(), PNG)
        finally:
            destination.shutdown()
            destination.server_close()
            thread.join()

    def test_https_rejects_self_signed_certificate(self):
        cert = self.cwd / "self-signed-cert.pem"
        key = self.cwd / "self-signed-key.pem"
        cert.write_text(SELF_SIGNED_CERT)
        key.write_text(SELF_SIGNED_KEY)
        backend = QuietHTTPServer(("127.0.0.1", 0), Backend)
        backend.daemon_threads = True
        backend.requests = queue.Queue()
        backend.started = threading.Event()
        backend.release = threading.Event()
        backend.redirect_to = "/v1/images/generations"
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(cert, key)
        backend.socket = context.wrap_socket(backend.socket, server_side=True)
        thread = threading.Thread(target=backend.serve_forever, daemon=True)
        thread.start()
        try:
            output = self.cwd / "rejected.png"
            session = self.session(BASE_URL=f"https://127.0.0.1:{backend.server_port}/v1")
            reply = session.request("tools/call", {"name": "generate_image",
                                                   "arguments": {"prompt": "x", "output_path": str(output)}})
            self.assertTrue("error" in reply or reply["result"].get("isError"), reply)
            self.assertFalse(output.exists())
            self.assertTrue(backend.requests.empty())
        finally:
            backend.shutdown()
            backend.server_close()
            thread.join()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--server", type=Path, required=True)
    args, remaining = parser.parse_known_args()
    SERVER = args.server.resolve(strict=True)
    unittest.main(argv=[__file__, *remaining], verbosity=2)
