"""Offline checks of the provider helpers: stub processes and synthetic data only."""

import asyncio
import atexit
import contextlib
import io
import json
import os
import signal
import socket
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest import mock

from PIL import Image

import provider_adapter
import provider_fake
import provider_tools
import provider_twitch

LAB = Path(__file__).resolve().parent
SYSTEM_TEMP = Path(tempfile.gettempdir()).resolve()
# One root for the whole process, so a helper directory that gets cached stays valid.
SHARED = tempfile.TemporaryDirectory()
atexit.register(SHARED.cleanup)
PYTHON = "/usr/bin/python3"
SAFE_CODES = {
    "auth", "blocked", "invalid", "tool", "offline", "timeout",
    "unsupported", "failed", "denied", "expired", "vault", "config",
}
CANARY = "canary-must-not-leak"
BUS = "unix:path=/nonexistent/vault-bus"
CLIENT = "syntheticclientid"
MP4 = b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isomiso2" + bytes(64)
CLIP = "youtube:DemoClip001"
THUMB = "https://i.ytimg.com/vi/DemoClip001/hqdefault.jpg"
MEDIA = "https://r1.googlevideo.com/videoplayback?synthetic=1"
POISON = {
    "DBUS_SESSION_BUS_ADDRESS": "unix:path=/nonexistent/desktop-bus",
    "HTTP_PROXY": "http://127.0.0.1:9", "HTTPS_PROXY": "http://127.0.0.1:9",
    "https_proxy": "http://127.0.0.1:9", "ALL_PROXY": "http://127.0.0.1:9",
    "PYTHONPATH": "/nonexistent", "NODE_OPTIONS": "--require=/nonexistent",
    "LD_LIBRARY_PATH": "/nonexistent", "OAUTH_TOKEN": CANARY, "SENTRY_DSN": CANARY,
    "TWITCH_CLIENT_ID": CANARY, "SSH_AUTH_SOCK": "/nonexistent",
}

STUB = r'''
import json, os, socket, subprocess, sys, time
from pathlib import Path

base, role, flags = Path(sys.argv[1]), sys.argv[2], sys.argv[3:]
CANARY = "canary-must-not-leak"


def control(name):
    path = base / (role + "." + name)
    return path.read_bytes() if path.exists() else None


def emit(data):
    sys.stdout.buffer.write(data)
    sys.stdout.buffer.flush()


def note(name, value):
    with open(base / name, "a") as log:
        log.write(value + "\n")


def hang(head=b""):
    child = subprocess.Popen(
        [sys.executable, "-I", "-c", "import time; time.sleep(30)", str(base)],
        stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    emit(head)
    note("grandchildren", str(child.pid))
    time.sleep(30)
    sys.exit(1)


if role in ("worker", "twitch"):
    stdin = sys.stdin.buffer.readline()
elif role in ("fetcher", "echo"):
    stdin = sys.stdin.buffer.read()
else:
    stdin = b""
note("calls.jsonl", json.dumps({
    "role": role, "pid": os.getpid(), "argv": flags, "env": dict(os.environ),
    "cwd": os.getcwd(), "stdin": stdin.decode("latin-1"),
}))
if control("stderr") is not None:
    sys.stderr.buffer.write(control("stderr"))
    sys.stderr.flush()
if control("hang") is not None:
    hang(control("head") or b"")

code = int(control("exit") or 0)
reply = control("reply")
if reply is not None:
    if role == "worker":
        reply = reply.replace(b"__ID__", json.loads(stdin)["id"].encode())
    emit(reply)
    sys.exit(code)
if control("exit") is not None:
    sys.exit(code)

if role == "echo":
    emit(stdin)
elif role == "flood":
    for _ in range(int(flags[0])):
        emit(bytes(1024 * 1024))
elif role == "worker":
    request = json.loads(stdin)
    query = request["query"]
    if query == "slow":
        hang()
    if query == "failed":
        sys.stderr.write(CANARY)
        sys.exit(1)
    if query == "blocked":
        emit(json.dumps({"id": request["id"], "ok": False, "error": {
            "code": "provider_unavailable", "message": CANARY}}).encode() + b"\n")
        sys.exit(0)
    count = {"empty": 0, "many": 20}.get(query, 3)
    videos = [{
        "video_id": "DemoClip%03d" % number, "title": "Local clip %d" % number, "author": "Fixture",
        "duration": "0:10", "metadata": "Synthetic",
        "thumbnail_url": "https://i.ytimg.com/vi/DemoClip%03d/hqdefault.jpg" % number,
        "channel_id": None, "channel_avatar": None,
    } for number in range(1, count + 1)]
    emit(json.dumps({"id": request["id"], "ok": True, "result": {
        "kind": "video_page", "videos": videos, "feed_id": "1", "page": 0,
        "continuation": None}}).encode() + b"\n")
elif role == "resolver":
    emit(json.dumps({
        "_type": "video", "id": flags[-1].rpartition("v=")[2], "ext": "mp4", "protocol": "https",
        "url": "https://r1.googlevideo.com/videoplayback?synthetic=1",
        "vcodec": "avc1.64001F", "acodec": "mp4a.40.2", "is_live": False,
        "live_status": "not_live", "has_drm": False,
    }).encode())
elif role == "fetcher":
    delay = control("delay")
    if delay is not None:
        marker = base / ("active-%d" % os.getpid())
        marker.touch()
        note("peaks", str(len(list(base.glob("active-*")))))
        time.sleep(float(delay))
        marker.unlink()
    if b"videoplayback" in stdin:
        emit((base / "clip.mp4").read_bytes() + b"200")
    else:
        emit((base / "thumb.png").read_bytes() + b"200")
elif role == "loopback":
    sys.stdin.buffer.read()
    link = socket.socket()
    link.settimeout(20)
    link.connect(("127.0.0.1", int((base / "port").read_text())))
    while chunk := link.recv(65536):
        emit(chunk)
elif role == "twitch":
    operation = json.loads(stdin)["op"]
    if operation == "logout":
        emit(b'{"state":"signedout"}\n')
        sys.exit(0)
    if operation == "login":
        emit(b'{"state":"device","code":"ABCD-EFGH"}\n')
        time.sleep(0.1)
    videos = [{
        "login": login, "title": "Local " + login, "author": login, "metadata": "Synthetic",
        "thumbnail": "https://static-cdn.jtvnw.net/previews-ttv/live_user_" + login + ".jpg",
    } for login in ("localone", "localtwo")]
    emit(json.dumps({"state": "ready", "login": "fixture", "videos": videos}).encode() + b"\n")
elif role == "streamlink":
    emit(b"G" + bytes(187))
    time.sleep(30)
'''


class Guard:
    """Refuses DNS, outside connections and any process but the stubs.

    Audit hooks cannot be removed, so this one is switched on for each test only.
    Refusals are also recorded because the code under test may swallow the exception.
    """

    active = False
    stub = None
    violations = []

    @classmethod
    def hook(cls, event, arguments):
        if not cls.active:
            return
        refused = False
        if event in ("subprocess.Popen", "os.posix_spawn"):
            command = [os.fsdecode(part) for part in arguments[1]]
            scripts = (str(cls.stub), str(LAB / "provider_fake.py"))
            refused = (os.fsdecode(arguments[0]) != PYTHON or command[1:3] != ["-I", "-B"]
                       or len(command) < 4 or command[3] not in scripts)
        elif event in ("os.system", "os.exec", "os.spawn", "socket.gethostbyname", "socket.gethostbyaddr"):
            refused = True
        elif event == "socket.getaddrinfo":
            refused = arguments[0] not in (None, "127.0.0.1", b"127.0.0.1")
        elif event in ("socket.connect", "socket.sendto", "socket.sendmsg"):
            address = arguments[1]
            refused = address is not None and not (isinstance(address, tuple) and address[0] == "127.0.0.1")
        if refused:
            cls.violations.append(event)
            raise PermissionError("offline test guard refused " + event)


sys.addaudithook(Guard.hook)


def gone(pid, timeout=4.0):
    deadline = time.monotonic() + timeout
    while True:
        try:
            state = Path(f"/proc/{pid}/stat").read_text().rpartition(")")[2].split()[0]
        except (FileNotFoundError, ProcessLookupError):
            return True
        if state in ("Z", "X"):
            return True
        if time.monotonic() > deadline:
            return False
        time.sleep(0.02)


@contextlib.contextmanager
def captured_output():
    """Collects what this process and its children write to the standard descriptors."""
    collected = []
    with tempfile.TemporaryFile() as sink:
        sys.stdout.flush()
        sys.stderr.flush()
        saved = os.dup(1), os.dup(2)
        os.dup2(sink.fileno(), 1)
        os.dup2(sink.fileno(), 2)
        python_output = io.StringIO()
        try:
            with contextlib.redirect_stdout(python_output), contextlib.redirect_stderr(python_output):
                yield collected
        finally:
            for target, copy in zip((1, 2), saved):
                os.dup2(copy, target)
                os.close(copy)
            sink.seek(0)
            collected.append(sink.read() + python_output.getvalue().encode())


class Offline:
    """Mixin: private HOME and cwd, a poisoned desktop environment and the guard."""

    def setUp(self):
        directory = tempfile.TemporaryDirectory(dir=SHARED.name)
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name).resolve()
        # The launcher gives this process a private HOME; helpers are rooted there.
        home = self.root / "private-home"
        home.mkdir(mode=0o700)
        environment = mock.patch.dict(os.environ, POISON | {"HOME": str(home), "PATH": "/nonexistent"}, clear=True)
        environment.start()
        self.addCleanup(environment.stop)
        temporary = mock.patch.object(tempfile, "tempdir", SHARED.name)
        temporary.start()
        self.addCleanup(temporary.stop)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(self.root)

        self.stubs = self.root / "stubs"
        self.stubs.mkdir(mode=0o700)
        self.stub = self.stubs / "stub.py"
        self.stub.write_text(STUB, encoding="utf-8")
        (self.stubs / "clip.mp4").write_bytes(MP4)
        (self.stubs / "thumb.png").write_bytes(picture("PNG", (64, 36), (255, 0, 0)))
        self.tools = provider_tools.Tools(
            worker=self.prefix("worker"), resolver=self.prefix("resolver"),
            fetcher=self.prefix("fetcher"), twitch=self.prefix("twitch"),
            streamlink=self.prefix("streamlink"), vault_bus=BUS, client_id=CLIENT,
        )
        Guard.stub = self.stub
        Guard.violations = []
        Guard.active = True
        self.addCleanup(self.finish)

    def finish(self):
        Guard.active = False
        for pid in self.helper_pids():
            # Only kill what still carries this test's private path, so a reused PID is left alone.
            with contextlib.suppress(FileNotFoundError, ProcessLookupError, PermissionError):
                if str(self.root).encode() in Path(f"/proc/{pid}/cmdline").read_bytes():
                    os.kill(pid, signal.SIGKILL)
        self.assertEqual(Guard.violations, [], "something tried to leave the offline sandbox")

    def prefix(self, role):
        return (PYTHON, "-I", "-B", str(self.stub), str(self.stubs), role)

    def control(self, role, name, value=b""):
        (self.stubs / f"{role}.{name}").write_bytes(value)

    def release(self, role, name):
        (self.stubs / f"{role}.{name}").unlink()

    def calls(self, role=None):
        log = self.stubs / "calls.jsonl"
        if not log.exists():
            return []
        # A line without its newline is still being written.
        lines = [line for line in log.read_text().splitlines(keepends=True) if line.endswith("\n")]
        entries = [json.loads(line) for line in lines]
        return [entry for entry in entries if role is None or entry["role"] == role]

    def grandchildren(self):
        log = self.stubs / "grandchildren"
        return [int(line) for line in log.read_text().split()] if log.exists() else []

    def helper_pids(self):
        return [entry["pid"] for entry in self.calls()] + self.grandchildren()

    def wait_until(self, condition, timeout=8.0):
        deadline = time.monotonic() + timeout
        while not condition():
            self.assertLess(time.monotonic(), deadline, "timed out waiting for a stub")
            time.sleep(0.02)

    def assert_private(self, entry, vault=False):
        environment = entry["env"]
        self.assertEqual(environment["PATH"], "/usr/bin:/bin")
        allowed = {"DBUS_SESSION_BUS_ADDRESS", "TWITCH_CLIENT_ID"} if vault else set()
        self.assertFalse((POISON.keys() - allowed) & environment.keys())
        if vault:
            self.assertEqual(environment["DBUS_SESSION_BUS_ADDRESS"], BUS)
            self.assertEqual(environment["TWITCH_CLIENT_ID"], CLIENT)
        private = [entry["cwd"], environment["HOME"]]
        private += [value for name, value in environment.items() if name.startswith("XDG_")]
        for folder in private:
            self.assertTrue(Path(folder).is_relative_to(SYSTEM_TEMP), "helper folder is not temporary")


def picture(kind, size, colour):
    output = io.BytesIO()
    Image.new("RGB", size, colour).save(output, kind)
    return output.getvalue()


class AsyncCase(Offline, unittest.IsolatedAsyncioTestCase):
    async def refused(self, awaitable, codes=SAFE_CODES, timeout=10.0):
        with self.assertRaises(provider_tools.ProviderError) as caught:
            await asyncio.wait_for(awaitable, timeout)
        error = caught.exception
        self.assertIn(error.code, codes)
        for text in (str(error), repr(error)):
            self.assertNotIn(CANARY, text)
            self.assertNotIn("://", text)
            self.assertNotIn(str(self.root), text)
        return error

    async def cancelled_group(self, awaitable):
        """Cancels a hanging call once its stub has a child of its own; both must die."""
        task = asyncio.ensure_future(awaitable)
        deadline = time.monotonic() + 8
        while not self.grandchildren():
            self.assertFalse(task.done(), "the call ended before it could be cancelled")
            self.assertLess(time.monotonic(), deadline)
            await asyncio.sleep(0.02)
        pids = self.helper_pids()
        task.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await asyncio.wait_for(task, 5)
        for pid in pids:
            self.assertTrue(gone(pid), "a helper outlived its cancelled call")


class UrlRules(Offline, unittest.TestCase):
    def test_only_the_listed_hosts_and_paths_are_allowed(self):
        for url, media in (
            (THUMB, False),
            ("https://i9.ytimg.com/vi_webp/DemoClip001/hqdefault.webp", False),
            ("https://static-cdn.jtvnw.net/previews-ttv/live_user_localone-440x248.jpg", False),
            ("https://static-cdn.jtvnw.net/jtv_user_pictures/synthetic.png", False),
            (MEDIA, True),
        ):
            with self.subTest(url=url):
                self.assertTrue(provider_tools.allowed_url(url, media))

    def test_everything_else_is_refused(self):
        tail = "/vi/DemoClip001/a.jpg"
        for url in (
            "", "not a url", "file:///etc/hostname", "ftp://i.ytimg.com" + tail,
            "http://i.ytimg.com" + tail, "//i.ytimg.com" + tail,
            "https://i.ytimg.com.example.invalid" + tail, "https://example.invalid" + tail,
            "https://i.ytimg.com." + tail, "https://i.ytimg.com:443" + tail,
            "https://user@i.ytimg.com" + tail, "https://user:pass@i.ytimg.com" + tail,
            "https://example.invalid\\@i.ytimg.com" + tail, "https://127.0.0.1" + tail,
            "https://i.ytimg.com/elsewhere/a.jpg", "https://static-cdn.jtvnw.net/elsewhere/a.jpg",
            THUMB + "#part", THUMB + "\n", THUMB + "\r", THUMB + "\x00", THUMB + '"', THUMB + "'",
            THUMB + "\\a", MEDIA,
        ):
            with self.subTest(url=url):
                self.assertFalse(provider_tools.allowed_url(url, False))
        for url in (
            THUMB, "https://googlevideo.com/videoplayback", "https://r1.googlevideo.com/other",
            "https://r1.googlevideo.com.example.invalid/videoplayback",
            "https://xgooglevideo.com/videoplayback", "http://r1.googlevideo.com/videoplayback",
            "https://r1.googlevideo.com:8443/videoplayback", MEDIA + "#part", MEDIA + '"',
            MEDIA + "\nurl = x",
        ):
            with self.subTest(url=url):
                self.assertFalse(provider_tools.allowed_url(url, True))

    def test_child_environment_is_built_from_nothing(self):
        environment = provider_tools.child_env()
        self.assertEqual(environment["PATH"], "/usr/bin:/bin")
        self.assertFalse(POISON.keys() & environment.keys())
        self.assertTrue(Path(environment["HOME"]).is_relative_to(SYSTEM_TEMP))
        environment["PATH"] = "changed"
        self.assertEqual(provider_tools.child_env()["PATH"], "/usr/bin:/bin")

    def test_a_home_that_is_not_private_is_refused(self):
        shared = self.root / "shared-home"
        shared.mkdir()
        shared.chmod(0o755)
        for home in ("", "relative", str(shared), str(self.root / "absent")):
            with self.subTest(home=home), mock.patch.dict(os.environ, {"HOME": home}), \
                    self.assertRaises(provider_tools.ProviderError) as caught:
                provider_tools.child_env()
            self.assertEqual(caught.exception.code, "config")


class Bounded(AsyncCase):
    async def test_data_goes_through_stdin_and_output_is_returned(self):
        reply = await provider_tools.bounded(self.prefix("echo"), b"synthetic\n", 64, 8.0)
        self.assertEqual(reply, b"synthetic\n")
        entry, = self.calls("echo")
        self.assertNotIn("synthetic", " ".join(entry["argv"]))
        self.assert_private(entry)

    async def test_output_time_and_exit_status_are_bounded(self):
        await self.refused(provider_tools.bounded(self.prefix("flood") + ("8",), b"", 4096, 8.0))
        self.control("fail", "exit", b"3")
        self.control("fail", "stderr", CANARY.encode())
        with captured_output() as output:
            await self.refused(provider_tools.bounded(self.prefix("fail"), b"", 64, 8.0))
        self.assertNotIn(CANARY.encode(), output[0])
        self.control("slow", "hang")
        started = time.monotonic()
        await self.refused(provider_tools.bounded(self.prefix("slow"), b"", 64, 1.0), {"timeout"})
        self.assertLess(time.monotonic() - started, 5)
        for pid in self.helper_pids():
            self.assertTrue(gone(pid), "a helper outlived its time limit")

    async def test_cancelling_kills_the_whole_group(self):
        self.control("slow", "hang")
        await self.cancelled_group(provider_tools.bounded(self.prefix("slow"), b"", 64, 20.0))

    async def test_a_missing_program_is_a_tool_error(self):
        # Never spawned: an empty prefix stands for a tool the launcher did not find.
        tools = provider_tools.Tools(worker=(), resolver=(), fetcher=())
        await self.refused(provider_adapter.search(tools, 1, "local"), {"tool"})
        await self.refused(provider_adapter.resolve(tools, CLIP), {"tool"})
        await self.refused(provider_tools.fetch(tools, THUMB, 64, 2.0), {"tool"})
        await self.refused(provider_twitch.open_live(tools, "twitch:localone"), {"tool"})


class Fetch(AsyncCase):
    async def test_the_url_is_passed_on_stdin_only(self):
        body = (self.stubs / "thumb.png").read_bytes()
        self.assertEqual(await provider_tools.fetch(self.tools, THUMB, 1 << 20, 8.0), body)
        entry, = self.calls("fetcher")
        self.assertEqual(entry["argv"][0], "--disable")
        self.assertNotIn("://", " ".join(entry["argv"]))
        self.assertIn(THUMB, entry["stdin"])
        for flag in ("-L", "--location", "-k", "--insecure", "--cookie", "--netrc", "--user", "--proxy"):
            self.assertNotIn(flag, entry["argv"])
        self.assert_private(entry)

    async def test_a_refused_url_never_starts_the_fetcher(self):
        for url in ("https://example.invalid/a", THUMB + '"\nurl = "x', "file:///etc/hostname"):
            with self.subTest(url=url):
                await self.refused(provider_tools.fetch(self.tools, url, 64, 4.0))
        self.assertEqual(self.calls(), [])

    async def test_only_status_200_within_the_limit_is_accepted(self):
        self.control("fetcher", "reply", b"x" * 64 + b"200")
        self.assertEqual(await provider_tools.fetch(self.tools, THUMB, 64, 8.0), b"x" * 64)
        for reply in (b"body302", b"body404", b"body000", b"", b"20", b"x" * 4096 + b"200"):
            with self.subTest(size=len(reply), end=reply[-3:]):
                self.control("fetcher", "reply", reply)
                await self.refused(provider_tools.fetch(self.tools, THUMB, 64, 8.0))

    async def test_transfers_over_loopback_are_complete_or_time_out(self):
        server = socket.socket()
        self.addCleanup(server.close)
        try:
            server.bind(("127.0.0.1", 0))
            server.listen(1)
            server.settimeout(8)
            with socket.socket() as probe:
                probe.settimeout(1)
                probe.connect(server.getsockname())
                server.accept()[0].close()
        except PermissionError:
            raise
        except OSError:
            self.skipTest("this network namespace has no loopback")
        (self.stubs / "port").write_text(str(server.getsockname()[1]))
        tools = provider_tools.Tools(worker=(), resolver=(), fetcher=self.prefix("loopback"))
        body = bytes(range(256)) * 4096
        done = threading.Event()

        def serve(parts, hold):
            with contextlib.suppress(OSError):
                connection = server.accept()[0]
                with connection:
                    for part in parts:
                        connection.sendall(part)
                    if hold:
                        done.wait(8)

        for parts, hold in (((body[:4000], body[4000:], b"200"), False), ((b"partial",), True)):
            thread = threading.Thread(target=serve, args=(parts, hold), daemon=True)
            thread.start()
            if hold:
                await self.refused(provider_tools.fetch(tools, THUMB, 2 << 20, 1.5), {"timeout"})
            else:
                self.assertEqual(await provider_tools.fetch(tools, THUMB, 2 << 20, 8.0), body)
            done.set()
            thread.join(9)
            self.assertFalse(thread.is_alive())
            done.clear()


class Metadata(Offline, unittest.TestCase):
    def assert_plain(self, item):
        for text, limit in ((item.title, 512), (item.author, 256), (item.duration, 50), (item.metadata, 300)):
            self.assertTrue(text)
            self.assertLessEqual(len(text.encode()), limit)
            self.assertNotIn("://", text)
            for character in text:
                point = ord(character)
                self.assertFalse(point < 32 or 127 <= point < 160 or 0x2028 <= point <= 0x202E
                                 or 0x2066 <= point <= 0x2069, "unsafe character survived")

    def test_both_key_types_are_accepted_and_empty_fields_get_a_dash(self):
        for key in (CLIP, "youtube:a_b-C123456", "twitch:local_one", "twitch:" + "a" * 25):
            with self.subTest(key=key):
                item = provider_adapter.safe_item(key, "Title", "", "", "", None)
                self.assertEqual((item.key, item.title, item.author, item.duration, item.metadata, item.thumbnail),
                                 (key, "Title", "\u2014", "\u2014", "\u2014", None))

    def test_other_keys_are_refused(self):
        for key in (
            "", "DemoClip001", "youtube:short", "youtube:DemoClip0012", "youtube:DemoClip00/",
            "youtube:DemoClip00\n", CLIP + "\n", "youtube:Dem\u00f6Clip001", "twitch:", "twitch:Upper",
            "twitch:" + "a" * 26, "twitch:a-b", "twitch:a/b", "vimeo:localone",
        ):
            with self.subTest(key=key):
                self.assertIsNone(provider_adapter.safe_item(key, "Title", "a", "b", "c", None))

    def test_unsafe_text_never_survives(self):
        for text in (
            "a\tb", "a\nb", "a\rb", "a\x00b", "a\x1bb", "a\x7fb", "a\x85b", "a\u2028b",
            "a\u202eb", "a\u2066b", "see https://example.invalid/x", "\u00e9" * 600, "x" * 2000,
        ):
            for position in range(4):
                fields = ["Title", "Author", "0:10", "Meta"]
                fields[position] = text
                with self.subTest(text=text[:40], position=position):
                    item = provider_adapter.safe_item(CLIP, *fields, None)
                    if item is not None:
                        self.assert_plain(item)

    def test_a_disallowed_thumbnail_is_dropped(self):
        for url in ("https://example.invalid/a.jpg", "http://i.ytimg.com/vi/x/a.jpg", MEDIA):
            item = provider_adapter.safe_item(CLIP, "Title", "a", "b", "c", url)
            self.assertTrue(item is None or item.thumbnail is None)


class Search(AsyncCase):
    def reply(self, value):
        data = value if isinstance(value, bytes) else json.dumps(value).encode() + b"\n"
        # The worker's id is a JSON string; the stub copies the request's own.
        self.control("worker", "reply", data)

    def page(self, videos, **extra):
        result = {"kind": "video_page", "videos": videos, "feed_id": "1", "page": 0, "continuation": None}
        return {"id": "__ID__", "ok": True, "result": result} | extra

    async def test_one_anonymous_request_returns_clean_items(self):
        items = await provider_adapter.search(self.tools, 7, "local orbit")
        self.assertEqual([item.key for item in items], [f"youtube:DemoClip00{n}" for n in (1, 2, 3)])
        self.assertEqual(items[0].thumbnail, THUMB)
        entry, = self.calls()
        self.assertEqual(entry["role"], "worker")
        self.assertTrue(entry["stdin"].endswith("\n"))
        request = json.loads(entry["stdin"])
        self.assertEqual(set(request), {"id", "method", "query"})
        self.assertIsInstance(request["id"], str)
        self.assertEqual((request["method"], request["query"]), ("search", "local orbit"))
        self.assertNotIn("local orbit", " ".join(entry["argv"]))
        self.assert_private(entry)

    async def test_malformed_results_are_skipped_without_samples(self):
        good = {"video_id": "DemoClip002", "title": "Kept", "author": "", "duration": "",
                "metadata": "", "thumbnail_url": None}
        self.reply(self.page([None, 3, "x", {}, good | {"video_id": "bad"}, good | {"title": 4}, good]))
        items = await provider_adapter.search(self.tools, 1, "local")
        self.assertEqual([item.key for item in items], ["youtube:DemoClip002"])
        self.reply(self.page([]))
        self.assertEqual(await provider_adapter.search(self.tools, 2, "local"), [])

    async def test_bad_replies_become_fixed_errors(self):
        error = {"id": "__ID__", "ok": False, "error": {"code": "account_required", "message": CANARY}}
        for reply in (
            b"", b"not json " + CANARY.encode() + b"\n", [], None, error,
            self.page([]) | {"id": "999999999"}, self.page([]) | {"ok": "true"},
            {"id": "__ID__", "ok": True}, {"id": "__ID__", "ok": True, "result": {"kind": "status"}},
            self.page("videos"), b"x" * (2 * 1024 * 1024 + 1),
        ):
            with self.subTest(reply=str(reply)[:60]):
                self.reply(reply)
                await self.refused(provider_adapter.search(self.tools, 3, "local"))

    async def test_a_session_in_a_reply_is_never_taken(self):
        self.reply(self.page([], session_update={"cookie": CANARY, "account_index": 0, "history_sync": True}))
        try:
            items = await provider_adapter.search(self.tools, 1, "local")
        except provider_tools.ProviderError as error:
            self.assertNotIn(CANARY, str(error))
        else:
            self.assertEqual(items, [])


class Thumbnail(AsyncCase):
    def item(self, url=THUMB):
        return provider_adapter.Item(CLIP, "Title", "Author", "0:10", "Meta", url)

    def serve(self, body):
        self.control("fetcher", "reply", body + b"200")

    async def test_images_become_opaque_bgra_at_the_card_size(self):
        for kind, size in (("PNG", (64, 36)), ("JPEG", (32, 100)), ("WEBP", (640, 10))):
            with self.subTest(kind=kind):
                self.serve(picture(kind, size, (255, 0, 0)))
                raw = await provider_adapter.thumbnail(self.tools, self.item())
                self.assertEqual(len(raw), 448 * 252 * 4)
                blue, green, red, alpha = raw[:4]
                self.assertLess(max(blue, green), 16)
                self.assertGreater(red, 240)
                self.assertEqual(alpha, 255)
                self.assertEqual(set(raw[3::4]), {255})

    async def test_other_formats_and_oversized_images_are_refused(self):
        for name, body in (
            ("garbage", b"not an image"), ("gif", picture("GIF", (8, 8), (0, 0, 0))),
            ("bmp", picture("BMP", (8, 8), (0, 0, 0))), ("side", picture("PNG", (4097, 1), (0, 0, 0))),
            ("pixels", picture("PNG", (4096, 2000), (0, 0, 0))), ("bytes", bytes(2 * 1024 * 1024 + 1)),
        ):
            with self.subTest(name=name):
                self.serve(body)
                await self.refused(provider_adapter.thumbnail(self.tools, self.item()))

    async def test_no_allowed_address_means_no_request(self):
        for url in (None, "https://example.invalid/a.png", MEDIA):
            with self.subTest(url=url):
                await self.refused(provider_adapter.thumbnail(self.tools, self.item(url)))
        self.assertEqual(self.calls(), [])


class Resolve(AsyncCase):
    INFO = {
        "_type": "video", "id": "DemoClip001", "url": MEDIA, "ext": "mp4", "protocol": "https",
        "vcodec": "avc1.64001F", "acodec": "mp4a.40.2", "is_live": False, "live_status": "not_live",
        "has_drm": False,
    }

    async def test_the_resolver_is_anonymous_and_its_arguments_are_fixed(self):
        self.assertEqual(await provider_adapter.resolve(self.tools, CLIP), MP4)
        resolver, = self.calls("resolver")
        self.assertEqual(resolver["argv"], [
            "--ignore-config", "--no-plugin-dirs", "--no-cache-dir", "--no-playlist", "--no-warnings",
            "--socket-timeout", "8", "--retries", "0", "--extractor-retries", "0", "--no-js-runtimes",
            "-f", "best[ext=mp4][protocol=https]", "-J", "--",
            "https://www.youtube.com/watch?v=DemoClip001",
        ])
        self.assert_private(resolver)
        fetcher, = self.calls("fetcher")
        self.assertIn(MEDIA, fetcher["stdin"])
        self.assert_private(fetcher)

    async def test_bad_keys_start_nothing(self):
        for key in ("", "DemoClip001", "youtube:../../etc", "youtube:--exec=xx", "twitch:localone",
                    CLIP + "&list=x", CLIP + "\n"):
            with self.subTest(key=key):
                await self.refused(provider_adapter.resolve(self.tools, key))
        self.assertEqual(self.calls(), [])

    async def test_unsuitable_formats_are_never_fetched(self):
        for change in (
            {"id": "DemoClip002"}, {"url": "http://r1.googlevideo.com/videoplayback"},
            {"url": "https://example.invalid/videoplayback"}, {"url": None}, {"ext": "webm"},
            {"protocol": "m3u8_native"}, {"url": "https://manifest.googlevideo.com/api/manifest/hls"},
            {"vcodec": "none"}, {"acodec": "none"}, {"is_live": True, "live_status": "is_live"},
            {"has_drm": True}, {"_type": "playlist", "entries": []},
        ):
            with self.subTest(change=change):
                self.control("resolver", "reply", json.dumps(self.INFO | change).encode())
                await self.refused(provider_adapter.resolve(self.tools, CLIP))
        for reply in (b"", b"[]", b"null", CANARY.encode()):
            with self.subTest(reply=reply):
                self.control("resolver", "reply", reply)
                await self.refused(provider_adapter.resolve(self.tools, CLIP))
        self.assertEqual(self.calls("fetcher"), [])

    async def test_the_download_must_be_a_bounded_mp4(self):
        for body in (b"", b"<html>" + CANARY.encode(), b"\x1a\x45\xdf\xa3" + bytes(64)):
            with self.subTest(body=body[:8]):
                self.control("fetcher", "reply", body + b"200")
                await self.refused(provider_adapter.resolve(self.tools, CLIP))
        tools = provider_tools.Tools(
            worker=(), resolver=self.prefix("resolver"), fetcher=self.prefix("flood") + ("97",),
        )
        await self.refused(provider_adapter.resolve(tools, CLIP), timeout=30.0)


class Twitch(AsyncCase):
    async def feed(self, verb, query="", device=None):
        codes = []

        async def record(code):
            codes.append(code)

        result = await asyncio.wait_for(
            provider_twitch.twitch_feed(self.tools, verb, query, device or record), 10)
        return result, codes

    def reply(self, *lines):
        self.control("twitch", "reply", b"".join(
            line if isinstance(line, bytes) else json.dumps(line).encode() + b"\n" for line in lines))

    async def test_each_verb_sends_one_operation_to_the_only_helper_with_the_vault(self):
        for verb, operation, query in (
            ("A", "login", ""), ("F", "following", ""), ("B", "streams", ""),
            ("Q", "search", "local"), ("O", "logout", ""),
        ):
            with self.subTest(verb=verb):
                (login, items), codes = await self.feed(verb, query)
                entry = self.calls("twitch")[-1]
                request = json.loads(entry["stdin"])
                self.assertEqual(request["op"], operation)
                self.assertEqual(request.get("query", ""), query)
                self.assertLessEqual(set(request), {"op", "query"})
                self.assert_private(entry, vault=True)
                self.assertEqual(codes, ["ABCD-EFGH"] if verb == "A" else [])
                if verb == "O":
                    self.assertEqual((login, items), ("", []))
                else:
                    self.assertEqual(login, "fixture")
                    self.assertEqual([item.key for item in items], ["twitch:localone", "twitch:localtwo"])
                    self.assertEqual({item.duration for item in items}, {"LIVE"})
        self.assertEqual(len(self.calls()), 5)

    async def test_the_code_arrives_while_the_helper_is_still_waiting(self):
        # A reader that buffers all output would never call back and this would time out.
        self.control("twitch", "hang")
        self.control("twitch", "head", b'{"state":"device","code":"WAIT-0001"}\n')
        seen = asyncio.Event()

        async def device(code):
            self.assertEqual(code, "WAIT-0001")
            seen.set()

        task = asyncio.ensure_future(provider_twitch.twitch_feed(self.tools, "A", "", device))
        await asyncio.wait_for(seen.wait(), 8)
        while not self.grandchildren():
            await asyncio.sleep(0.02)
        pids = self.helper_pids()
        task.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await asyncio.wait_for(task, 5)
        for pid in pids:
            self.assertTrue(gone(pid), "the helper or its keyring child outlived a cancel")

    async def test_errors_keep_their_safe_code_only(self):
        for code in ("auth", "denied", "expired", "vault", "config", "offline", "timeout"):
            with self.subTest(code=code):
                self.reply({"state": "error", "code": code})
                await self.refused(self.feed("F"), {code})
        self.reply({"state": "error", "code": CANARY})
        await self.refused(self.feed("F"))

    async def test_output_outside_the_protocol_is_refused(self):
        ready = {"state": "ready", "login": "fixture", "videos": []}
        for lines in (
            (), (CANARY.encode() + b"\n",), ({"state": "other"},), ([],),
            ({"state": "device", "code": "abc"},), ({"state": "device", "code": "https://x.invalid"},),
            ({"state": "device", "code": "A" * 17},), ({"state": "ready", "login": "Bad Login", "videos": []},),
            ({"state": "ready", "login": "fixture", "videos": "x"},), (ready | {"access_token": CANARY},),
            (ready, ready), (ready, CANARY.encode() + b"\n"), (b"x" * (2 * 1024 * 1024),),
        ):
            with self.subTest(lines=str(lines)[:70]):
                self.reply(*lines)
                codes = []

                async def device(code):
                    codes.append(code)

                await self.refused(self.feed("A", device=device))
                self.assertEqual(codes, [])

    async def test_unsafe_channels_and_addresses_are_dropped(self):
        video = {"login": "localone", "title": "T", "author": "A", "metadata": "M",
                 "thumbnail": "https://example.invalid/a.jpg"}
        self.reply({"state": "ready", "login": "fixture", "videos": [video, video | {"login": "../x"}]})
        try:
            (_login, items), _codes = await self.feed("F")
        except provider_tools.ProviderError as error:
            self.assertIn(error.code, SAFE_CODES)
        else:
            self.assertLessEqual({item.key for item in items}, {"twitch:localone"})
            self.assertEqual({item.thumbnail for item in items} - {None}, set())

    async def test_the_relay_is_anonymous_and_leaves_the_stream_unread(self):
        process, descriptor = await asyncio.wait_for(
            provider_twitch.open_live(self.tools, "twitch:localone"), 10)
        try:
            self.assertTrue(os.get_blocking(descriptor))
            data = b""
            while len(data) < 188:
                data += await asyncio.wait_for(asyncio.to_thread(os.read, descriptor, 188 - len(data)), 5)
            self.assertEqual(data, b"G" + bytes(187))
            entry, = self.calls()
            self.assert_private(entry)
            argv = entry["argv"]
            self.assertEqual(argv[-4:], ["--stdout", "--", "https://www.twitch.tv/localone", "best"])
            self.assertEqual(argv[argv.index("--webbrowser") + 1], "false")
            for flag in ("--config", "--twitch-api-header", "--http-cookie", "--http-header",
                         "--plugin-dir", "--plugin-dirs", "--webbrowser-executable", "--retry-streams",
                         "--twitch-disable-ads", "--twitch-access-token-param"):
                self.assertFalse(any(part == flag or part.startswith(flag + "=") for part in argv), flag)
        finally:
            os.close(descriptor)
            await asyncio.wait_for(provider_twitch.stop_live(process), 5)
        self.assertIsNotNone(process.returncode)
        self.assertTrue(gone(process.pid))

    async def test_stopping_and_cancelling_reap_the_relay_group(self):
        self.control("streamlink", "hang")
        self.control("streamlink", "head", b"G" * 188)
        process, descriptor = await asyncio.wait_for(
            provider_twitch.open_live(self.tools, "twitch:localone"), 10)
        os.close(descriptor)
        while not self.grandchildren():
            await asyncio.sleep(0.02)
        await asyncio.wait_for(provider_twitch.stop_live(process), 5)
        for pid in self.helper_pids():
            self.assertTrue(gone(pid), "the relay left a process behind")

        (self.stubs / "grandchildren").unlink()
        self.release("streamlink", "head")
        await self.cancelled_group(provider_twitch.open_live(self.tools, "twitch:localtwo"))

    async def test_a_relay_that_says_nothing_or_a_bad_login_fails(self):
        for key in ("twitch:", "twitch:Upper", "twitch:a/../b", "twitch:--config", CLIP):
            with self.subTest(key=key):
                await self.refused(provider_twitch.open_live(self.tools, key))
        self.assertEqual(self.calls(), [])
        self.control("streamlink", "exit", b"1")
        self.control("streamlink", "stderr", CANARY.encode())
        with captured_output() as output:
            await self.refused(provider_twitch.open_live(self.tools, "twitch:localone"))
        self.assertNotIn(CANARY.encode(), output[0])


class FirstData(AsyncCase):
    """The wait for a relay's first bytes, against a bare pipe."""

    def pipe(self):
        read_fd, write_fd = os.pipe()
        self.addCleanup(os.close, read_fd)
        writer = open(write_fd, "wb", buffering=0)
        self.addCleanup(writer.close)
        return read_fd, writer

    async def test_a_split_preamble_is_awaited_and_left_unread(self):
        read_fd, writer = self.pipe()
        task = asyncio.ensure_future(provider_twitch._first_data(read_fd))
        for part in (MP4[:1], MP4[1:8], MP4[8:15]):
            writer.write(part)
            await asyncio.sleep(0.05)
            self.assertFalse(task.done(), "handed over without a whole preamble")
        writer.write(MP4[15:16])
        await asyncio.wait_for(task, 5)
        self.assertEqual(os.read(read_fd, 64), MP4[:16])

    async def test_a_preamble_followed_by_a_close_is_still_delivered(self):
        read_fd, writer = self.pipe()
        writer.write(MP4[:16])
        writer.close()
        await asyncio.wait_for(provider_twitch._first_data(read_fd), 5)

    async def test_an_empty_or_truncated_stream_fails_at_once(self):
        for length in (0, 1, 15):
            with self.subTest(length=length):
                read_fd, writer = self.pipe()
                task = asyncio.ensure_future(provider_twitch._first_data(read_fd))
                await asyncio.sleep(0.05)
                writer.write(MP4[:length])
                writer.close()
                with self.assertRaises(provider_twitch.RelayEnded):
                    await asyncio.wait_for(task, 5)

    async def test_a_stalled_preamble_times_out_without_spinning(self):
        read_fd, writer = self.pipe()
        writer.write(MP4[:8])
        with mock.patch.object(provider_twitch, "_LIVE_START_SECONDS", 0.5):
            started = time.process_time()
            await self.refused(provider_twitch._first_data(read_fd), {"timeout"})
        self.assertLess(time.process_time() - started, 0.25)

    async def test_a_relay_is_reaped_when_cancelled_or_cut_short(self):
        self.control("streamlink", "reply", b"G" * 15)
        await self.refused(provider_twitch.open_live(self.tools, "twitch:localone"), {"failed"})
        self.release("streamlink", "reply")
        self.control("streamlink", "hang")
        self.control("streamlink", "head", b"G" * 8)
        await self.cancelled_group(provider_twitch.open_live(self.tools, "twitch:localtwo"))


class FakeTools(AsyncCase):
    """The stand-ins that the automated smoke run uses."""

    def setUp(self):
        super().setUp()
        self.fake = self.root / "fake"
        (self.fake / "offline").mkdir(mode=0o700, parents=True)
        (self.fake / "offline/scene-0.mp4").write_bytes(MP4)
        self.tools = provider_fake.fake_tools(self.fake)

    async def test_every_command_is_the_fake_script(self):
        for command in (self.tools.worker, self.tools.resolver, self.tools.fetcher,
                        self.tools.twitch, self.tools.streamlink):
            self.assertEqual(command[:4], (PYTHON, "-I", "-B", str(LAB / "provider_fake.py")))
        self.assertNotIn(self.tools.vault_bus, (BUS, POISON["DBUS_SESSION_BUS_ADDRESS"]))

    async def test_youtube_queries_select_fixed_outcomes(self):
        items = await asyncio.wait_for(provider_adapter.search(self.tools, 1, "local"), 10)
        self.assertEqual([(item.key, item.title) for item in items], [
            (CLIP, "Local orbit"), ("youtube:DemoClip002", "Local forest"),
            ("youtube:DemoClip003", "Local coast"),
        ])
        self.assertEqual(len(await provider_adapter.thumbnail(self.tools, items[0])), 448 * 252 * 4)
        self.assertEqual(await provider_adapter.resolve(self.tools, CLIP), MP4)
        self.assertEqual(await provider_adapter.search(self.tools, 2, "empty"), [])
        other = await provider_adapter.search(self.tools, 3, "other")
        self.assertEqual([item.key for item in other], ["youtube:DemoClip003", CLIP])
        await self.refused(provider_adapter.search(self.tools, 4, "blocked"), {"blocked", "auth"})
        await self.refused(provider_adapter.search(self.tools, 5, "failed"), {"failed", "offline"})
        await self.refused(provider_adapter.resolve(self.tools, "youtube:DemoClip004"))

    async def test_twitch_signs_in_and_out_with_synthetic_channels(self):
        codes = []

        async def device(code):
            codes.append(code)

        login, items = await asyncio.wait_for(
            provider_twitch.twitch_feed(self.tools, "A", "", device), 10)
        self.assertEqual(login, "fixture")
        self.assertEqual(len(codes), 1)
        self.assertGreaterEqual(len(items), 6)
        self.assertLessEqual({"twitch:localone", "twitch:localtwo"}, {item.key for item in items})
        for item in items:
            self.assertTrue(item.thumbnail.startswith("https://static-cdn.jtvnw.net/previews-ttv/"))
        self.assertEqual(
            await asyncio.wait_for(provider_twitch.twitch_feed(self.tools, "O", "", device), 10), ("", []))


if __name__ == "__main__":
    unittest.main()
