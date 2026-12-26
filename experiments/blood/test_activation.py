"""Offline checks of the portal activation: stand-in helpers and a stand-in portal, never a bus."""

import asyncio
import json
import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

import activation

BUS = "unix:path=/nonexistent/test-bus"
CODE = "ABCD-1234"
URL = "https://www.twitch.tv/activate?public=true&device-code=ABCD-1234"
CANARY = "owner-canary-value"
REQUESTS = "/org/freedesktop/portal/desktop/request/1_42/"
HOSTILE_CODES = (
    "",
    "ABC",
    "A" * 17,
    "abcd-efgh",
    "ABCD EFGH",
    "ABCD\n",
    "ABCD&X=1",
    "ABCD%20",
    "../ABCD",
    "ABCD#EF",
    "\u00c4BCD",
    "https://example.invalid/",
)
HOSTILE_BUSES = (
    "",
    "autolaunch:",
    "tcp:host=localhost,port=1",
    "unix:path=relative",
    "unix:path=/one;unix:path=/two",
    "unixexec:path=/bin/sh",
    "unix:path=/one,argv1=two",
)

HELPER = """\
import json, os, sys, time
root, mode = {root!r}, {mode!r}
line = sys.stdin.buffer.readline()
record = {{"argv": sys.argv, "env": dict(os.environ), "stdin": line.decode(), "pid": os.getpid()}}
with open(root + "/record.part", "w") as file:
    json.dump(record, file)
os.replace(root + "/record.part", root + "/record.json")
if mode == "hang":
    sys.stdin.buffer.read()
    open(root + "/closed", "w").close()
    sys.exit(1)
if mode == "stubborn":
    time.sleep(60)
sys.exit(0 if mode == "ok" else 1)
"""


class Helper(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        home = self.root / "home"
        home.mkdir(mode=0o700)
        owner = {"GTV_CANARY": CANARY, "DBUS_SESSION_BUS_ADDRESS": "unix:path=/owner"}
        environment = mock.patch.dict(os.environ, {"HOME": str(home), **owner})
        environment.start()
        self.addCleanup(environment.stop)

    def helper(self, mode):
        script = self.root / "helper.py"
        script.write_text(HELPER.format(root=str(self.root), mode=mode))
        command = (sys.executable, "-I", "-B", str(script), "--portal-helper")
        patch = mock.patch.object(activation, "_COMMAND", command)
        patch.start()
        self.addCleanup(patch.stop)

    def record(self):
        return json.loads((self.root / "record.json").read_text())

    async def started(self):
        async with asyncio.timeout(10):
            while not (self.root / "record.json").exists():
                await asyncio.sleep(0.01)

    def assert_reaped(self):
        with self.assertRaises(ProcessLookupError):
            os.kill(self.record()["pid"], 0)

    def test_the_helper_is_this_file_run_isolated(self):
        path = str(Path(activation.__file__).resolve())
        self.assertEqual(
            activation._COMMAND, ("/usr/bin/python3", "-I", "-B", path, "--portal-helper")
        )

    async def test_the_code_travels_only_on_stdin(self):
        self.helper("ok")
        before = dict(os.environ)
        self.assertIs(await activation.PortalActivation(BUS)(CODE), True)
        self.assertEqual(dict(os.environ), before)
        record = self.record()
        self.assertEqual(record["stdin"], CODE + "\n")
        for argument in record["argv"]:
            self.assertNotIn(CODE, argument)
            self.assertNotIn("://", argument)
        env = record["env"]
        self.assertEqual(env["DBUS_SESSION_BUS_ADDRESS"], BUS)
        self.assertNotIn(CANARY, env.values())
        self.assertEqual(
            set(env) - {"LC_CTYPE"},
            {
                "PATH",
                "LANG",
                "HOME",
                "TMPDIR",
                "XDG_CONFIG_HOME",
                "XDG_DATA_HOME",
                "XDG_CACHE_HOME",
                "XDG_STATE_HOME",
                "DBUS_SESSION_BUS_ADDRESS",
            },
        )
        self.assert_reaped()

    async def test_a_failing_helper_is_reported(self):
        self.helper("fail")
        self.assertIs(await activation.PortalActivation(BUS)(CODE), False)
        self.assert_reaped()

    async def test_hostile_input_starts_nothing(self):
        spawn = mock.AsyncMock()
        with mock.patch.object(asyncio, "create_subprocess_exec", spawn):
            for code in HOSTILE_CODES:
                self.assertIs(await activation.PortalActivation(BUS)(code), False, repr(code))
            for bus in HOSTILE_BUSES:
                self.assertIs(await activation.PortalActivation(bus)(CODE), False, repr(bus))
        spawn.assert_not_called()

    async def test_a_shared_home_starts_nothing(self):
        os.chmod(os.environ["HOME"], 0o755)
        spawn = mock.AsyncMock()
        with mock.patch.object(asyncio, "create_subprocess_exec", spawn):
            self.assertIs(await activation.PortalActivation(BUS)(CODE), False)
        spawn.assert_not_called()

    async def test_a_missing_helper_is_reported(self):
        with mock.patch.object(activation, "_COMMAND", ("/nonexistent/helper",)):
            self.assertIs(await activation.PortalActivation(BUS)(CODE), False)

    async def test_cancelling_lets_the_helper_close_its_request(self):
        self.helper("hang")
        task = asyncio.create_task(activation.PortalActivation(BUS)(CODE))
        await self.started()
        task.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await task
        self.assertTrue((self.root / "closed").exists())
        self.assert_reaped()

    async def test_a_helper_that_ignores_cancellation_is_killed(self):
        self.helper("stubborn")
        with mock.patch.object(activation, "_CLOSE_SECONDS", 0.2):
            task = asyncio.create_task(activation.PortalActivation(BUS)(CODE))
            await self.started()
            began = time.monotonic()
            task.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await task
        self.assertLess(time.monotonic() - began, 10)
        self.assert_reaped()

    async def test_a_silent_helper_times_out(self):
        self.helper("hang")
        with mock.patch.object(activation, "_HELPER_SECONDS", 3.0):
            self.assertIs(await activation.PortalActivation(BUS)(CODE), False)
        self.assertTrue((self.root / "closed").exists())
        self.assert_reaped()

    def test_the_real_helper_refuses_bad_input_quietly(self):
        env = {"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8", "HOME": os.environ["HOME"]}
        for data in (b"", b"bad code\n", b"A" * 64, b"ABCD-1234", CODE.encode() + b"\n"):
            # No bus is in the environment, so even the good code goes nowhere.
            done = subprocess.run(
                activation._COMMAND, input=data, env=env, capture_output=True, timeout=10
            )
            self.assertEqual((done.returncode, done.stdout, done.stderr), (1, b"", b""))
        done = subprocess.run(
            activation._COMMAND[:-1], input=b"", env=env, capture_output=True, timeout=10
        )
        self.assertEqual(done.returncode, 2)


class BusError(Exception):
    pass


class Variant:
    def __init__(self, signature, value):
        self.signature, self.value = signature, value

    def unpack(self):
        return self.value


class Portal:
    """Stands in for Gio, GLib and the portal. `script` plays the events of one main loop."""

    def __init__(self, script=lambda _portal: None):
        self.script = script
        self.addresses, self.calls, self.closed = [], [], []
        self.subscriptions = {}
        self.issued = 0
        self.quit_requested = False
        self.watch = self.expire = self.reply = None
        self.gio = SimpleNamespace(
            DBusConnection=SimpleNamespace(new_for_address_sync=self.connect),
            DBusConnectionFlags=SimpleNamespace(AUTHENTICATION_CLIENT=1, MESSAGE_BUS_CONNECTION=8),
            DBusSignalFlags=SimpleNamespace(NONE=0),
            DBusCallFlags=SimpleNamespace(NONE=0, NO_AUTO_START=1),
        )
        self.glib = SimpleNamespace(
            Error=BusError,
            Variant=Variant,
            VariantType=str,
            PRIORITY_DEFAULT=0,
            IOCondition=SimpleNamespace(IN=1, ERR=8, HUP=16),
            MainLoop=lambda: SimpleNamespace(run=self.run, quit=self.quit),
            io_add_watch=self.add_watch,
            timeout_add_seconds=self.add_timeout,
        )

    def connect(self, address, _flags, _observer, _cancellable):
        self.addresses.append(address)
        return self

    def set_exit_on_close(self, _value):
        pass

    def get_unique_name(self):
        return ":1.42"

    def signal_subscribe(self, sender, interface, member, path, _arg0, _flags, callback):
        self.issued += 1
        self.subscriptions[self.issued] = (sender, interface, member, path, callback)
        return self.issued

    def signal_unsubscribe(self, number):
        del self.subscriptions[number]

    def call(self, bus_name, path, interface, method, parameters, *rest):
        self.calls.append((bus_name, path, interface, method, parameters))
        self.reply = rest[-1]

    def call_finish(self, result):
        if isinstance(result, Exception):
            raise result
        return result

    def call_sync(self, bus_name, path, interface, method, *_):
        self.closed.append((bus_name, path, interface, method))

    def add_watch(self, _descriptor, _priority, _condition, callback):
        self.watch = callback

    def add_timeout(self, _seconds, callback):
        self.expire = callback

    def run(self):
        self.script(self)
        if not self.quit_requested:
            raise AssertionError("the request would never end")

    def quit(self):
        self.quit_requested = True

    def token(self):
        return self.calls[0][4].value[2]["handle_token"].value

    def accept(self, handle=None):
        self.reply(self, Variant("(o)", (handle or REQUESTS + self.token(),)))

    def respond(self, status):
        (callback,) = [entry[4] for entry in self.subscriptions.values()]
        callback(self, None, None, None, None, Variant("(ua{sv})", (status, {})))


class Request(unittest.TestCase):
    def setUp(self):
        self.stop, self.hold = os.pipe()
        self.addCleanup(os.close, self.stop)
        self.addCleanup(os.close, self.hold)

    def open(self, portal, code=CODE, bus=BUS):
        return activation._open_portal(code, bus, self.stop, portal.gio, portal.glib)

    def assert_closed(self, portal, path):
        self.assertEqual(
            portal.closed,
            [("org.freedesktop.portal.Desktop", path, "org.freedesktop.portal.Request", "Close")],
        )

    def test_it_asks_the_portal_for_the_fixed_address(self):
        portal = Portal(lambda portal: (portal.accept(), portal.respond(0)))
        self.assertIs(self.open(portal), True)
        self.assertEqual(portal.addresses, [BUS])
        ((bus_name, path, interface, method, parameters),) = portal.calls
        self.assertEqual(
            (bus_name, path, interface, method),
            (
                "org.freedesktop.portal.Desktop",
                "/org/freedesktop/portal/desktop",
                "org.freedesktop.portal.OpenURI",
                "OpenURI",
            ),
        )
        self.assertEqual(parameters.signature, "(ssa{sv})")
        self.assertEqual(parameters.value[:2], ("", URL))
        self.assertEqual(set(parameters.value[2]), {"handle_token"})
        ((sender, _interface, member, handle, _callback),) = portal.subscriptions.values()
        self.assertEqual(
            (sender, member, handle),
            ("org.freedesktop.portal.Desktop", "Response", REQUESTS + portal.token()),
        )
        self.assertEqual(portal.closed, [])

    def test_a_refused_or_ended_request_is_a_failure(self):
        for status in (1, 2):
            portal = Portal(lambda portal: (portal.accept(), portal.respond(status)))
            self.assertIs(self.open(portal), False)
            self.assertEqual(portal.closed, [])

    def test_an_answer_may_come_before_the_reply(self):
        portal = Portal(lambda portal: portal.respond(0))
        self.assertIs(self.open(portal), True)

    def test_an_older_portal_may_choose_its_own_path(self):
        chosen = REQUESTS + "other"
        portal = Portal(lambda portal: (portal.accept(chosen), portal.respond(0)))
        self.assertIs(self.open(portal), True)
        self.assertEqual([entry[3] for entry in portal.subscriptions.values()], [chosen])

    def test_cancelling_closes_the_request(self):
        portal = Portal(lambda portal: (portal.accept(), portal.watch()))
        self.assertIs(self.open(portal), False)
        self.assert_closed(portal, REQUESTS + portal.token())

    def test_timing_out_before_a_reply_closes_the_expected_request(self):
        portal = Portal(lambda portal: portal.expire())
        self.assertIs(self.open(portal), False)
        self.assert_closed(portal, REQUESTS + portal.token())

    def test_a_failed_call_is_a_failure(self):
        portal = Portal(lambda portal: portal.reply(portal, BusError(CANARY)))
        self.assertIs(self.open(portal), False)
        self.assertEqual(len(portal.calls), 1)

    def test_an_earlier_cancel_sends_nothing(self):
        os.write(self.hold, b"x")
        portal = Portal()
        self.assertIs(self.open(portal), False)
        self.assertEqual(portal.calls, [])

    def test_hostile_input_never_connects(self):
        portal = Portal()
        for code in HOSTILE_CODES:
            self.assertIs(self.open(portal, code=code), False, repr(code))
        for bus in HOSTILE_BUSES:
            self.assertIs(self.open(portal, bus=bus), False, repr(bus))
        self.assertEqual(portal.addresses, [])

    def test_only_one_bounded_line_is_read(self):
        cases = (
            (b"ABCD-1234\n", CODE),
            (b"A" * 16 + b"\n", "A" * 16),
            (b"A" * 17 + b"\n", ""),
            (b"ABCD", ""),
            (b"ABCD\nEFGH\n", ""),
            (b"\xff\xfe\xfd\xfc\n", ""),
        )
        for data, expected in cases:
            read, write = os.pipe()
            try:
                os.write(write, data)
                os.close(write)
                self.assertEqual(activation._read_code(read), expected, repr(data))
            finally:
                os.close(read)


if __name__ == "__main__":
    unittest.main()
