"""Bounded helper processes and URL checks for the provider mode.

Helpers get a fresh environment, a private working directory and their own process group.
Failures are a fixed code, so no URL, path or provider message can reach a log.
"""

import asyncio
import contextlib
import os
import pwd
import re
import signal
import stat
from dataclasses import dataclass

# curl exit statuses; the rest are plain failures.
_CURL_ERRORS = {5: "offline", 6: "offline", 7: "offline", 28: "timeout", 63: "invalid"}
_THUMBNAIL_PATHS = {
    "i.ytimg.com": ("/vi/", "/vi_webp/"),
    "i9.ytimg.com": ("/vi/", "/vi_webp/"),
    "static-cdn.jtvnw.net": ("/previews-ttv/", "/jtv_user_pictures/"),
}
_MEDIA_HOST = re.compile(r"(?:[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\.)+googlevideo\.com")


class ProviderError(Exception):
    def __init__(self, code: str):
        super().__init__(code)
        self.code = code


@dataclass(frozen=True)
class Tools:
    """Trusted absolute command prefixes. The launcher builds them, never from user input."""

    worker: tuple[str, ...]
    resolver: tuple[str, ...]
    fetcher: tuple[str, ...]
    twitch: tuple[str, ...] = ()
    streamlink: tuple[str, ...] = ()
    vault_bus: str = ""
    client_id: str = ""


def _is_account_home(path: str) -> bool:
    try:
        return os.path.samefile(path, pwd.getpwuid(os.getuid()).pw_dir)
    except (KeyError, FileNotFoundError):
        return False


def child_env() -> dict[str, str]:
    """A helper's whole environment, rooted at this process's private HOME."""
    home = os.environ.get("HOME", "")
    try:
        if not os.path.isabs(home):
            raise ProviderError("config")
        info = os.lstat(home)
        # A helper must never see the account's own settings, cookies or caches.
        if (
            not stat.S_ISDIR(info.st_mode)
            or info.st_uid != os.getuid()
            or info.st_mode & 0o077
            or _is_account_home(home)
        ):
            raise ProviderError("config")
        env = {"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8", "HOME": home, "TMPDIR": home}
        for name in ("CONFIG", "DATA", "CACHE", "STATE"):
            directory = os.path.join(home, name.lower())
            os.makedirs(directory, mode=0o700, exist_ok=True)
            env[f"XDG_{name}_HOME"] = directory
    except OSError:
        raise ProviderError("config") from None
    return env


async def _settle(future: asyncio.Future) -> bool:
    """Waits for `future` through any number of cancels; true when one arrived."""
    cancelled = False
    while not future.done():
        try:
            await asyncio.wait((future,))
        except asyncio.CancelledError:
            cancelled = True
    return cancelled


async def _reap(process: asyncio.subprocess.Process) -> None:
    # Also after a clean exit: a helper may leave descendants behind.
    with contextlib.suppress(ProcessLookupError, PermissionError):
        os.killpg(process.pid, signal.SIGKILL)
    # wait() also waits for the pipes. Unread output, or a descendant that left the group,
    # would hold them open for good.
    transport = process._transport
    stdin = transport.get_pipe_transport(0)
    if stdin is not None:
        # abort() is only safe while data is still queued; a closed transport rejects it.
        if stdin.get_write_buffer_size():
            stdin.abort()
        else:
            stdin.close()
    stdout = transport.get_pipe_transport(1)
    if stdout is not None:
        stdout.close()
    waiter = asyncio.ensure_future(process.wait())
    if await _settle(waiter):
        raise asyncio.CancelledError
    waiter.result()


async def _spawn(argv: tuple[str, ...]) -> asyncio.subprocess.Process:
    if not argv or not os.path.isabs(argv[0]):
        raise ProviderError("tool")
    env = child_env()
    spawn = asyncio.ensure_future(
        asyncio.create_subprocess_exec(
            *argv,
            stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.DEVNULL,
            env=env,
            cwd=env["HOME"],
            start_new_session=True,
        )
    )
    try:
        return await asyncio.shield(spawn)
    except asyncio.CancelledError:
        # Cancelling the spawn itself would leave the group alive, so finish it and then reap.
        await _settle(spawn)
        if not spawn.cancelled() and spawn.exception() is None:
            await _reap(spawn.result())
        raise
    except (OSError, ValueError):
        raise ProviderError("tool") from None


async def _run(argv: tuple[str, ...], data: bytes, limit: int, timeout: float) -> tuple[int, bytes]:
    process = await _spawn(argv)
    output = bytearray()
    try:
        async with asyncio.timeout(timeout):
            # Buffered by the transport, so a helper that writes first cannot deadlock this.
            process.stdin.write(data)
            process.stdin.close()
            while chunk := await process.stdout.read(65536):
                if len(output) + len(chunk) > limit:
                    raise ProviderError("invalid")
                output += chunk
            status = await process.wait()
    except TimeoutError:
        raise ProviderError("timeout") from None
    except OSError:
        raise ProviderError("failed") from None
    finally:
        await _reap(process)
    return status, bytes(output)


async def bounded(argv: tuple[str, ...], data: bytes, limit: int, timeout: float) -> bytes:
    """Runs one helper on `data` and returns at most `limit` bytes of its output."""
    status, output = await _run(argv, data, limit, timeout)
    if status != 0:
        raise ProviderError("failed")
    return output


async def fetch(tools: Tools, url: str, limit: int, timeout: float) -> bytes:
    """Downloads an allowed URL of at most `limit` bytes; only status 200 counts."""
    if not (allowed_url(url, False) or allowed_url(url, True)):
        raise ProviderError("invalid")
    if not tools.fetcher:
        raise ProviderError("tool")
    argv = (
        *tools.fetcher,
        # curl honours --disable only as its first argument.
        "--disable",
        "--silent",
        "--globoff",
        "--max-redirs", "0",
        "--noproxy", "*",
        "--proto", "=https",
        "--max-filesize", str(limit),
        "--max-time", f"{timeout:.3f}",
        "--write-out", "%{http_code}",
        "--config", "-",
    )
    # On stdin, because signed media URLs must not show in the process list.
    config = f'url = "{url}"\n'.encode("ascii")
    status, output = await _run(argv, config, limit + 3, timeout)
    if status != 0:
        raise ProviderError(_CURL_ERRORS.get(status, "failed"))
    body, code = output[:-3], output[-3:]
    if code != b"200":
        raise ProviderError("blocked" if code in (b"401", b"403", b"429") else "failed")
    return body


def allowed_url(url: str, media: bool) -> bool:
    """Whether `url` is an HTTPS media (`media`) or thumbnail address on an expected host."""
    # Quotes and backslashes would also break out of the curl config line.
    if len(url) > 8192 or not all("!" <= char <= "~" and char not in "\"'\\#" for char in url):
        return False
    parts = re.fullmatch(r"https://([a-z0-9.-]+)(/[^?]*)(?:\?.*)?", url)
    if parts is None:
        return False
    host, path = parts.groups()
    if media:
        return path == "/videoplayback" and _MEDIA_HOST.fullmatch(host) is not None
    # curl collapses dot segments, which would step outside the allowed directory.
    if "%" in path or any(part in (".", "..") for part in path.split("/")):
        return False
    return path.startswith(_THUMBNAIL_PATHS.get(host, ()))