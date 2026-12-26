"""Runs the isolated Twitch account helper and the anonymous Streamlink relay.

Helper output, stderr and failures never pass through: callers get validated values or a fixed code.
"""

import asyncio
import contextlib
import fcntl
import json
import os
import re
import select
import signal
import struct
import termios

from provider_adapter import Item, safe_item
from provider_tools import ProviderError, Tools, child_env

_OPERATIONS = {"A": "login", "F": "following", "B": "streams", "Q": "search", "O": "logout"}
_ERRORS = frozenset(
    "auth blocked invalid tool offline timeout unsupported failed denied expired vault config".split()
)
_LOGIN = re.compile(r"[a-z0-9_]{1,25}")
_LIVE_KEY = re.compile(r"twitch:([a-z0-9_]{1,25})")
_DEVICE_CODE = re.compile(r"[A-Z0-9-]{4,16}")
_VIDEO_FIELDS = frozenset(("login", "title", "author", "metadata", "thumbnail"))
_LINE_LIMIT = 256 * 1024
_QUERY_LIMIT = 1024
_TEXT_LIMIT = 4096
_VIDEO_LIMIT = 100
_RESULT_LIMIT = 8
# Leaves time for the person to unlock their keyring.
_REQUEST_SECONDS = 60.0
# Outlasts Twitch's 30 minute device code, so the helper gets to report the expiry itself.
_APPROVAL_SECONDS = 1860.0
_LIVE_START_SECONDS = 20.0
_STOP_SECONDS = 1.0
# The player tells the container from these first bytes, so they must all be there.
_PREAMBLE_BYTES = 16


class RelayEnded(ProviderError):
    """The relay closed its pipe before sending a usable start of stream."""

    def __init__(self):
        super().__init__("failed")


async def twitch_feed(tools: Tools, verb: str, query: str, device) -> tuple[str, list[Item]]:
    """One account request. Returns (login, items), or ("", []) when signed out."""
    operation = _OPERATIONS.get(verb)
    if operation is None:
        raise ProviderError("unsupported")
    if not tools.twitch:
        raise ProviderError("tool")
    try:
        text = query if operation == "search" else ""
        if len(text.encode()) > _QUERY_LIMIT:
            raise ProviderError("invalid")
        request = json.dumps({"op": operation, "query": text}, ensure_ascii=False).encode() + b"\n"
    except UnicodeError:
        raise ProviderError("invalid") from None

    env = _env()
    # Only the account helper may reach the keyring.
    if tools.vault_bus:
        env["DBUS_SESSION_BUS_ADDRESS"] = tools.vault_bus
    if tools.client_id:
        env["TWITCH_CLIENT_ID"] = tools.client_id
    try:
        process = await _spawn(
            tools.twitch,
            env,
            stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE,
            limit=_LINE_LIMIT,
        )
    except (OSError, ValueError):
        raise ProviderError("tool") from None
    try:
        return await _converse(process, operation, request, device)
    finally:
        await stop_live(process)


async def open_live(tools: Tools, key: str) -> tuple[asyncio.subprocess.Process, int]:
    """Starts a public stream. The caller owns the process (see stop_live) and the read fd."""
    match = _LIVE_KEY.fullmatch(key)
    if match is None:
        raise ProviderError("invalid")
    if not tools.streamlink:
        raise ProviderError("tool")
    # No config, plugins, account or browser: a channel that demands more simply fails.
    argv = (
        *tools.streamlink,
        "--no-config",
        "--no-plugin-sideloading",
        "--no-plugin-cache",
        "--auto-version-check", "false",
        "--loglevel", "none",
        "--webbrowser", "false",
        "--retry-open", "1",
        "--stream-segment-attempts", "1",
        "--stdout",
        "--",
        f"https://www.twitch.tv/{match[1]}",
        "best",
    )
    try:
        read_fd, write_fd = os.pipe()
    except OSError:
        raise ProviderError("failed") from None
    process = None
    started = False
    try:
        try:
            process = await _spawn(argv, _env(), stdin=asyncio.subprocess.DEVNULL, stdout=write_fd)
        except (OSError, ValueError):
            raise ProviderError("tool") from None
        finally:
            # Otherwise the parent's copy would hide a relay that exits without any data.
            os.close(write_fd)
        await _first_data(read_fd)
        started = True
        return process, read_fd
    finally:
        if not started:
            try:
                if process is not None:
                    await stop_live(process)
            finally:
                os.close(read_fd)


async def stop_live(process: asyncio.subprocess.Process) -> None:
    """Ends a helper's whole process group and reaps it, even while being cancelled."""
    await _finish(_stop(process))


def _env() -> dict[str, str]:
    env = child_env()
    env.pop("DBUS_SESSION_BUS_ADDRESS", None)
    env.pop("TWITCH_CLIENT_ID", None)
    return env


async def _spawn(argv, env: dict[str, str], **options) -> asyncio.subprocess.Process:
    task = asyncio.ensure_future(
        asyncio.create_subprocess_exec(
            *argv,
            env=env,
            cwd=env["HOME"],
            stderr=asyncio.subprocess.DEVNULL,
            start_new_session=True,
            **options,
        )
    )
    try:
        return await asyncio.shield(task)
    except asyncio.CancelledError:
        # Cancelling the spawn itself would kill only the leader, not its group.
        await _finish(_abandon(task))
        raise


async def _abandon(spawn: asyncio.Future) -> None:
    with contextlib.suppress(OSError, ValueError):
        await _stop(await spawn)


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


async def _stop(process: asyncio.subprocess.Process) -> None:
    for number in (signal.SIGTERM, signal.SIGKILL):
        # Signalled even after the leader exits: its children may outlive it.
        with contextlib.suppress(ProcessLookupError, PermissionError):
            os.killpg(process.pid, number)
        with contextlib.suppress(TimeoutError, OSError):
            async with asyncio.timeout(_STOP_SECONDS):
                # Unread output would keep the pipe, and so wait(), from finishing.
                if process.stdout is not None:
                    while await process.stdout.read(65536):
                        pass
                await process.wait()


async def _converse(process, operation: str, request: bytes, device) -> tuple[str, list[Item]]:
    loop = asyncio.get_running_loop()
    try:
        async with asyncio.timeout(_REQUEST_SECONDS) as deadline:
            # A helper that already failed still has its error line to be read.
            with contextlib.suppress(ConnectionError):
                process.stdin.write(request)
                await process.stdin.drain()
            process.stdin.close()
            message = await _message(process.stdout)
            if message["state"] == "device":
                code = message.get("code")
                if (
                    operation != "login"
                    or message.keys() != {"state", "code"}
                    or not isinstance(code, str)
                    or _DEVICE_CODE.fullmatch(code) is None
                ):
                    raise ProviderError("invalid")
                deadline.reschedule(loop.time() + _APPROVAL_SECONDS)
                await device(code)
                message = await _message(process.stdout)
            if await process.stdout.read(1):
                raise ProviderError("invalid")
            status = await process.wait()
    except TimeoutError:
        raise ProviderError("timeout") from None
    except OSError:
        raise ProviderError("failed") from None
    return _result(message, operation, status)


async def _message(stdout: asyncio.StreamReader) -> dict:
    try:
        line = await stdout.readline()
        if not line:
            raise ProviderError("failed")
        if not line.endswith(b"\n"):
            raise ProviderError("invalid")
        message = json.loads(line.decode())
    except (ValueError, RecursionError):
        # The parser's exception quotes the line, which may hold the device code.
        raise ProviderError("invalid") from None
    if not isinstance(message, dict) or not isinstance(message.get("state"), str):
        raise ProviderError("invalid")
    return message


def _result(message: dict, operation: str, status: int) -> tuple[str, list[Item]]:
    state = message["state"]
    if state == "error" and message.keys() == {"state", "code"}:
        code = message["code"]
        raise ProviderError(code if isinstance(code, str) and code in _ERRORS else "invalid")
    if status:
        raise ProviderError("failed")
    if state == "signedout" and message.keys() == {"state"}:
        return "", []
    # A logout that ends any other way has not deleted the session.
    if state != "ready" or operation == "logout" or message.keys() != {"state", "login", "videos"}:
        raise ProviderError("invalid")
    login, videos = message["login"], message["videos"]
    if (
        not isinstance(login, str)
        or _LOGIN.fullmatch(login) is None
        or not isinstance(videos, list)
        or len(videos) > _VIDEO_LIMIT
    ):
        raise ProviderError("invalid")
    items: dict[str, Item] = {}
    for video in videos:
        item = _item(video)
        if item is not None and len(items) < _RESULT_LIMIT:
            items.setdefault(item.key, item)
    return login, list(items.values())


def _item(video) -> Item | None:
    if not isinstance(video, dict) or video.keys() != _VIDEO_FIELDS:
        raise ProviderError("invalid")
    thumbnail = video["thumbnail"]
    texts = [video[name] for name in ("login", "title", "author", "metadata")]
    if thumbnail is not None:
        texts.append(thumbnail)
    if not all(isinstance(text, str) and len(text) <= _TEXT_LIMIT for text in texts):
        raise ProviderError("invalid")
    login, title, author, metadata = texts[:4]
    if _LOGIN.fullmatch(login) is None:
        return None
    return safe_item(f"twitch:{login}", title, author, "LIVE", metadata, thumbnail)


async def _first_data(read_fd: int) -> None:
    """Waits for the start of the stream without consuming it: the player reads it all."""
    loop = asyncio.get_running_loop()
    changed = asyncio.Event()
    closed = False
    with select.epoll() as watcher:
        # Edge-triggered, or the bytes left unread would wake this continuously.
        watcher.register(read_fd, select.EPOLLIN | select.EPOLLET)

        def wake() -> None:
            nonlocal closed
            for _descriptor, events in watcher.poll(0):
                closed = closed or bool(events & (select.EPOLLHUP | select.EPOLLERR))
            changed.set()

        loop.add_reader(watcher.fileno(), wake)
        try:
            async with asyncio.timeout(_LIVE_START_SECONDS):
                while True:
                    await changed.wait()
                    changed.clear()
                    buffered = struct.unpack("i", fcntl.ioctl(read_fd, termios.FIONREAD, bytes(4)))[0]
                    if buffered >= _PREAMBLE_BYTES:
                        return
                    if closed:
                        raise RelayEnded
        except TimeoutError:
            raise ProviderError("timeout") from None
        finally:
            loop.remove_reader(watcher.fileno())
