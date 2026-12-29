"""Loopback OpenAI transcription adapter. No microphone or cloud connection is used."""
from email.parser import BytesParser
from email.policy import default
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Lock, Thread
import argparse
import ctypes
import ctypes.wintypes as wt
import io
import json
import re
import time
import unicodedata
import wave

import numpy as np
import psutil
import sherpa_onnx


def load_local_key(name):
    class Blob(ctypes.Structure):
        _fields_ = [("cbData", wt.DWORD), ("pbData", ctypes.POINTER(ctypes.c_ubyte))]
    crypt = ctypes.WinDLL("crypt32", use_last_error=True)
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    crypt.CryptUnprotectData.argtypes = [ctypes.POINTER(Blob), ctypes.c_void_p, ctypes.POINTER(Blob), ctypes.c_void_p, ctypes.c_void_p, wt.DWORD, ctypes.POINTER(Blob)]
    crypt.CryptUnprotectData.restype = wt.BOOL
    kernel.LocalFree.argtypes = [ctypes.c_void_p]
    kernel.LocalFree.restype = ctypes.c_void_p
    sealed = (Path.home() / ".sayhand" / (name + ".dat")).read_bytes()
    buffer = (ctypes.c_ubyte * len(sealed)).from_buffer_copy(sealed)
    source, output = Blob(len(sealed), buffer), Blob()
    if not crypt.CryptUnprotectData(ctypes.byref(source), None, None, None, None, 1, ctypes.byref(output)):
        raise RuntimeError("Local speech credential could not be opened")
    try:
        return ctypes.string_at(output.pbData, output.cbData).decode()
    finally:
        ctypes.memset(output.pbData, 0, output.cbData)
        kernel.LocalFree(output.pbData)


def normalize(text):
    """Normalize a program name without discarding negation or inventing an action."""
    text = re.sub(r"<\|[^|]+\|>", "", text)
    text = unicodedata.normalize("NFKC", text).strip()
    text = re.sub(r"(?i)(?<![a-z])q\s*q(?![a-z])", "QQ", text)
    command = re.fullmatch(
        r"(?P<prefix>(?:(?:请|帮我|麻烦|给我|先|现在|不要|别|不用|不必)\s*)*)"
        r"(?P<verb>打开|启动|运行|关闭|退出)\s*(?:腾讯)?(?:扣扣|抠抠|QQ)"
        r"(?P<suffix>(?:软件|程序|应用)?(?:一下|吧|。|!|！)*)",
        text,
    )
    if command:
        return command["prefix"] + command["verb"] + "QQ" + command["suffix"]
    return text


class Service:
    def __init__(self, config_path):
        self.config_path = Path(config_path)
        self.folder = self.config_path.parent
        self.config = json.loads(self.config_path.read_text(encoding="utf-8-sig"))
        self.bearer = "Bearer " + load_local_key(self.config["key_env"])
        self.model_name = self.config["model"]
        self.lock = Lock()
        self.completed = 0
        self.failed = 0
        self.recent = []  # In-memory only, protected by the local bearer key.
        self.owner_seen = time.monotonic()
        model = Path(__file__).parent / "model"
        self.recognizer = sherpa_onnx.OfflineRecognizer.from_sense_voice(
            model=str(model / "model.int8.onnx"),
            tokens=str(model / "tokens.txt"),
            num_threads=2,
            language="auto",
            use_itn=True,
            debug=False,
        )
        self.server = ThreadingHTTPServer(("127.0.0.1", int(self.config["port"])), Handler)
        self.server.service = self
        self.status()

    def status(self):
        data = {
            "service": "sayhand-local-speech",
            "engine": "sensevoice-int8",
            "state": "ready",
            "model": self.model_name,
            "pid": psutil.Process().pid,
            "successful_requests": self.completed,
            "errors": self.failed,
            "recording_microphone": False,
        }
        try:
            (self.folder / "status.json").write_text(json.dumps(data), encoding="utf-8")
        except OSError:
            pass

    def recognize(self, audio):
        started = time.monotonic()
        with wave.open(io.BytesIO(audio), "rb") as recording:
            if recording.getsampwidth() != 2:
                raise ValueError("Expected PCM16 WAV")
            rate = recording.getframerate()
            channels = recording.getnchannels()
            samples = np.frombuffer(recording.readframes(recording.getnframes()), dtype="<i2").astype(np.float32)
        if channels > 1:
            samples = samples.reshape(-1, channels).mean(axis=1)
        samples /= 32768.0
        seconds = len(samples) / rate
        rms = float(np.sqrt(np.mean(samples * samples))) if samples.size else 0.0
        if seconds < 0.20 or rms < 0.0008 or (seconds < 0.55 and rms < 0.008):
            raw, text = "", ""
        else:
            with self.lock:
                stream = self.recognizer.create_stream()
                stream.accept_waveform(rate, samples)
                self.recognizer.decode_stream(stream)
                raw = stream.result.text
            text = normalize(raw)
        diagnostics = {
            "raw_text": raw,
            "text": text,
            "audio_seconds": round(seconds, 2),
            "rms": round(rms, 5),
            "elapsed_seconds": round(time.monotonic() - started, 3),
        }
        with self.lock:
            self.recent = (self.recent + [diagnostics])[-5:]
            self.completed += 1
            self.status()
        return text

    def lifetime(self):
        while True:
            time.sleep(3)
            owner = str(Path(self.config["owner_executable"])).lower()
            alive = False
            for process in psutil.process_iter(["name", "exe"]):
                try:
                    if process.info["name"].lower() == "sayhand.exe" and (process.info["exe"] or "").lower() == owner:
                        alive = True
                        break
                except (psutil.Error, AttributeError):
                    continue
            if alive:
                self.owner_seen = time.monotonic()
            elif time.monotonic() - self.owner_seen > 60:
                self.server.shutdown()
                return

    def run(self):
        Thread(target=self.lifetime, daemon=True).start()
        self.server.serve_forever(poll_interval=0.3)


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.0"

    def log_message(self, *args):
        pass

    def send_json(self, status, value):
        body = json.dumps(value, ensure_ascii=False).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        try:
            self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError):
            pass

    def authorized(self):
        import hmac
        return hmac.compare_digest(self.headers.get("Authorization", ""), self.server.service.bearer)

    def do_GET(self):
        service = self.server.service
        if self.path == "/health":
            self.send_json(200, {"service": "sayhand-local-speech", "model": service.model_name, "engine": "sensevoice-int8", "ready": True, "pid": psutil.Process().pid})
        elif self.path.rstrip("/") in ["/models", "/v1/models"]:
            self.send_json(200, {"object": "list", "data": [{"id": service.model_name, "object": "model", "owned_by": "local"}]})
        elif self.path == "/v1/diagnostics" and self.authorized():
            with service.lock:
                self.send_json(200, {"recent": service.recent})
        else:
            self.send_json(404, {"error": {"message": "Unknown local speech endpoint"}})

    def do_POST(self):
        service = self.server.service
        if not self.authorized():
            self.send_json(401, {"error": {"message": "Invalid local speech credential"}})
            return
        if self.path.rstrip("/") != "/v1/audio/transcriptions":
            self.send_json(404, {"error": {"message": "Unknown local speech endpoint"}})
            return
        try:
            self.connection.settimeout(30)
            length = int(self.headers.get("Content-Length", "0"))
            if not 0 < length <= 20 * 1024 * 1024:
                self.send_json(413, {"error": {"message": "Invalid audio request size"}})
                return
            body = self.rfile.read(length)
            content_type = self.headers.get("Content-Type", "")
            if "\r" in content_type or "\n" in content_type:
                raise ValueError("Invalid multipart header")
            message = BytesParser(policy=default).parsebytes(
                ("Content-Type: " + content_type + "\r\nMIME-Version: 1.0\r\n\r\n").encode() + body
            )
            audio = None
            for part in message.iter_parts():
                if part.get_param("name", header="content-disposition") == "file":
                    audio = part.get_payload(decode=True)
                    break
            if not audio:
                raise ValueError("Missing WAV form field")
            self.send_json(200, {"text": service.recognize(audio)})
        except Exception as error:
            with service.lock:
                service.failed += 1
                service.status()
            self.send_json(500, {"error": {"message": "Local speech recognition failed", "type": type(error).__name__}})


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--config", required=True)
    args = parser.parse_args()
    try:
        Service(args.config).run()
    except Exception as error:
        folder = Path(args.config).parent
        with (folder / "neural-errors.log").open("a", encoding="utf-8") as stream:
            stream.write(type(error).__name__ + "\n")
        raise SystemExit(1)
