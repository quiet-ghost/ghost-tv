"""Opens the Twitch device-code page through the desktop portal, after the person asks for it.

The portal request runs in this file's own isolated helper, which alone is given the desktop
bus. The code reaches it on stdin, so it never shows in a process list.
"""

import asyncio
import contextlib
import os
import re
import secrets
import select
import signal
import sys
from pathlib import Path

_ACTIVATE = "https://www.twitch.tv/activate?public=true&device-code="
_DEVICE_CODE = re.compile(r"[A-Z0-9-]{4,16}")
# A single local socket; autolaunch, network and multiple addresses are refused.
_LOCAL_BUS = re.compile(r"unix:(?:path|abstract)=/[A-Za-z0-9_./\\*%-]*(?:,guid=[0-9a-f]{32})?")
_ROLE = "--portal-helper"
# Resolved at import: the session changes the working directory.
_COMMAND = ("/usr/bin/python3", "-I", "-B", str(Path(__file__).resolve()), _ROLE)
# The longest code and its newline.
_INPUT_LIMIT = 17
_PORTAL = "org.freedesktop.portal.Desktop"
_DESKTOP = "/org/freedesktop/portal/desktop"
_REQUEST = "org.freedesktop.portal.Request"
# Leaves time to answer an application chooser.
_PORTAL_SECONDS = 60
# Outlasts the helper's own limit, so that it can close its request.
_HELPER_SECONDS = 70.0
_CLOSE_SECONDS = 2.0
_CALL_MILLISECONDS = 25_000
_CLOSE_MILLISECONDS = 1_000


class PortalActivation:
    """`await activate(code)` is true once the portal reports that the page was opened.

    Cancelling the call closes the portal request. A browser that already opened stays open.
    """

    def __init__(self, bus: str):
        self._bus = bus if _LOCAL_BUS.fullmatch(bus) else ""

    async def __call__(self, code: str) -> bool:
        if not self._bus or _DEVICE_CODE.fullmatch(code) is None:
            return False
        # The isolated helper runs this file without its neighbours on the import path.
        from provider_tools import ProviderError, child_env

        try:
            env = child_env()
        except ProviderError:
            return False
        env["DBUS_SESSION_BUS_ADDRESS"] = self._bus
        spawn = asyncio.ensure_future(
            asyncio.create_subprocess_exec(
                *_COMMAND,
                stdin=asyncio.subprocess.PIPE,
                stdout=asyncio.subprocess.DEVNULL,
                stderr=asyncio.subprocess.DEVNULL,
                env=env,
                cwd=env["HOME"],
                start_new_session=True,
            )
        )
        try:
            process = await asyncio.shield(spawn)
        except asyncio.CancelledError:
            # Cancelling the spawn itself would leave the helper running.
            await _finish(_abandon(spawn))
            raise
        except (OSError, ValueError):
            return False
        try:
            async with asyncio.timeout(_HELPER_SECONDS):
                process.stdin.write(code.encode("ascii") + b"\n")
                return await process.wait() == 0
        except (TimeoutError, OSError):
            return False
        finally:
            await _finish(_stop(process))


async def _abandon(spawn: asyncio.Future) -> None:
    with contextlib.suppress(OSError, ValueError):
        await _stop(await spawn)


async def _stop(process: asyncio.subprocess.Process) -> None:
    # End of input asks the helper to close its portal request before it leaves.
    process.stdin.close()
    with contextlib.suppress(TimeoutError):
        async with asyncio.timeout(_CLOSE_SECONDS):
            await process.wait()
    with contextlib.suppress(ProcessLookupError, PermissionError):
        os.killpg(process.pid, signal.SIGKILL)
    await process.wait()


async def _finish(cleanup) -> None:
    """Completes `cleanup` through any number of cancels, then passes the cancel on."""
    task = asyncio.ensure_future(cleanup)
    cancelled = False
    while not task.done():
        try:
            await asyncio.wait((task,))
        except asyncio.CancelledError:
            cancelled = True
    if cancelled:
        raise asyncio.CancelledError
    task.result()


def _read_code(descriptor: int) -> str:
    """One bounded line holding a device code; empty for anything else."""
    line = b""
    while not line.endswith(b"\n"):
        chunk = os.read(descriptor, _INPUT_LIMIT + 1 - len(line))
        line += chunk
        if not chunk or len(line) > _INPUT_LIMIT:
            return ""
    code = line[:-1].decode("ascii", "replace")
    return code if _DEVICE_CODE.fullmatch(code) else ""


def _open_portal(code: str, bus: str, stop: int, gio, glib) -> bool:
    """One OpenURI request on `bus`, closed if it is not answered before `stop` becomes readable."""
    if _DEVICE_CODE.fullmatch(code) is None or _LOCAL_BUS.fullmatch(bus) is None:
        return False
    connection = gio.DBusConnection.new_for_address_sync(
        bus,
        gio.DBusConnectionFlags.AUTHENTICATION_CLIENT
        | gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION,
        None,
        None,
    )
    connection.set_exit_on_close(False)
    # Cancelled while connecting: nothing may open now.
    if select.select((stop,), (), (), 0)[0]:
        return False
    # The request's path is predictable from these, so the answer cannot arrive unheard.
    sender = connection.get_unique_name()[1:].replace(".", "_")
    token = f"ghost_tv_{secrets.token_hex(16)}"
    handle = f"{_DESKTOP}/request/{sender}/{token}"
    loop = glib.MainLoop()
    answers: list[int] = []

    def answered(*signal_arguments):
        answers.append(signal_arguments[-1].unpack()[0])
        loop.quit()

    def subscribe(path):
        return connection.signal_subscribe(
            _PORTAL, _REQUEST, "Response", path, None, gio.DBusSignalFlags.NONE, answered
        )

    subscription = subscribe(handle)

    def replied(source, result):
        nonlocal handle, subscription
        try:
            actual = source.call_finish(result).unpack()[0]
        except glib.Error:
            loop.quit()
            return
        # Older portals choose their own path.
        if actual != handle and not answers:
            connection.signal_unsubscribe(subscription)
            handle = actual
            subscription = subscribe(handle)

    def abandon(*_):
        loop.quit()
        return False

    glib.io_add_watch(
        stop,
        glib.PRIORITY_DEFAULT,
        glib.IOCondition.IN | glib.IOCondition.HUP | glib.IOCondition.ERR,
        abandon,
    )
    glib.timeout_add_seconds(_PORTAL_SECONDS, abandon)
    connection.call(
        _PORTAL,
        _DESKTOP,
        "org.freedesktop.portal.OpenURI",
        "OpenURI",
        glib.Variant(
            "(ssa{sv})", ("", _ACTIVATE + code, {"handle_token": glib.Variant("s", token)})
        ),
        glib.VariantType("(o)"),
        gio.DBusCallFlags.NONE,
        _CALL_MILLISECONDS,
        None,
        replied,
    )
    loop.run()
    if answers:
        return answers[0] == 0
    # Best effort: the request may be gone, or the portal may never have had it.
    with contextlib.suppress(glib.Error):
        connection.call_sync(
            _PORTAL,
            handle,
            _REQUEST,
            "Close",
            None,
            None,
            gio.DBusCallFlags.NO_AUTO_START,
            _CLOSE_MILLISECONDS,
            None,
        )
    return False


def _helper() -> int:
    try:
        code = _read_code(0)
        if not code:
            return 1
        from gi.repository import Gio, GLib

        bus = os.environ.get("DBUS_SESSION_BUS_ADDRESS", "")
        return 0 if _open_portal(code, bus, 0, Gio, GLib) else 1
    except Exception:
        # A traceback could quote the bus address or the code.
        return 1


if __name__ == "__main__":
    sys.exit(_helper() if sys.argv[1:] == [_ROLE] else 2)
