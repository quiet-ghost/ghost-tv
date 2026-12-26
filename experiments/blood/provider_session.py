"""Serves the player's requests over one private packet socket, running a helper only when asked."""

import asyncio
import contextlib
import dataclasses
import os
import re
import shutil
import socket
import sys
import threading
from collections.abc import Awaitable, Callable
from functools import partial
from pathlib import Path

from provider_adapter import resolve, search, thumbnail
from provider_tools import ProviderError, Tools
from provider_twitch import RelayEnded, open_live, stop_live, twitch_feed

PACKET = 24576
ROWS = 8
KEYS = 256
THUMBNAIL = 448 * 252 * 4
ACCEPTED = re.compile(rb"K\t([1-9][0-9]{0,7})")
# For the sign-in awaiting approval: open its page, open it again, or copy its code to a mock.
APPROVAL_ACTION = re.compile(rb"([JGY])\t([1-9][0-9]{0,7})")
COMMAND = re.compile(r"([SPAFBQO])\t([1-9][0-9]{0,7})(?:\t([^\t]*))?")
KEY = re.compile(r"youtube:[A-Za-z0-9_-]{11}|twitch:[a-z0-9_]{1,25}")
LOGIN = re.compile(r"[a-z0-9_]{1,25}")
DEVICE_CODE = re.compile(r"[A-Z0-9-]{4,16}")
# Controls and bidi overrides could disguise what is being asked for.
UNSAFE = re.compile(r"[\x00-\x1f\x7f-\x9f\u2028\u2029\u202a-\u202e\u2066-\u2069]")
CODES = frozenset(
    "auth blocked invalid tool offline timeout unsupported failed denied expired vault config".split()
)
# After any of these the account can no longer be vouched for.
ACCOUNT_LOST = frozenset("auth denied expired vault config".split())


def valid_argument(verb, argument):
    if verb == "P":
        return argument is not None and KEY.fullmatch(argument) is not None
    if verb not in ("S", "Q"):
        return argument is None
    return (
        bool(argument)
        and argument == argument.strip()
        and not UNSAFE.search(argument)
        and len(argument.encode()) <= 1024
        and len(argument.encode("utf-16-le")) <= 400
    )


# Takes a device code and says whether it did what it was asked.
CodeAction = Callable[[str], Awaitable[bool]]


@dataclasses.dataclass
class Approval:
    """A sign-in awaiting approval. Its device code is kept no longer than this."""

    ticket: int
    code: str = dataclasses.field(default="", repr=False)
    opened: bool = False
    # Keyed by reply letter, so that an opening and a copy do not block each other.
    jobs: dict[str, asyncio.Task] = dataclasses.field(default_factory=dict)


class Session:
    """One player's jobs, playable keys, live relays and scratch files."""

    def __init__(
        self, link: socket.socket, peer: int, media: Path, tools: Tools, *,
        activate: CodeAction | None = None, mock_copy: CodeAction | None = None, theater=None,
    ):
        self.link, self.peer, self.media, self.tools = link, peer, media, tools
        # Nothing is opened, copied or remembered unless the caller supplies the means.
        self.activate, self.mock_copy, self.theater = activate, mock_copy, theater
        self.approval: Approval | None = None
        self.released = False
        self.ticket = 0
        self.login = ""
        # Insertion ordered, so the least recently seen key is dropped first.
        self.keys: dict[str, None] = {}
        self.jobs: dict[str, asyncio.Task] = {}
        # The stream the player is on, the one it has been sent but not accepted, and those ending.
        self.relay: asyncio.subprocess.Process | None = None
        self.offered: tuple[int, asyncio.subprocess.Process] | None = None
        self.stopping: set[asyncio.Task] = set()
        self.plays: list[Path] = []
        # Read once: only an explicit opt-in adds status lines or watches a relay.
        self.diagnose = os.environ.get("GTV_BLOOD_VIDEO_DIAG") == "1"
        self.watchers: set[asyncio.Task] = set()

    async def serve(self, closing: threading.Event):
        loop = asyncio.get_running_loop()
        # asyncio's default report would print exception text, which can hold private data.
        loop.set_exception_handler(lambda *_: print("run: a provider task failed", file=sys.stderr))
        try:
            with contextlib.suppress(OSError):
                self.restore_theater()
                while True:
                    packet = await loop.sock_recv(self.link, PACKET + 1)
                    if not packet or closing.is_set():
                        break
                    if not self.released:
                        self.release_peer()
                    if len(packet) <= PACKET:
                        await self.command(packet)
        finally:
            await self.reset("catalog", "media", "logout")

    def release_peer(self):
        """The player has its end once it speaks; drop ours so that its exit reads as a hangup."""
        null = os.open(os.devnull, os.O_RDONLY)
        try:
            # Reuses the number, so it cannot be handed to another file while the caller holds it.
            os.dup2(null, self.peer, inheritable=False)
        finally:
            os.close(null)
        self.released = True

    def restore_theater(self):
        # An unreadable preference only means starting in the regular layout.
        if self.theater is not None:
            with contextlib.suppress(Exception):
                if self.theater.load():
                    self.send("W", 1)

    async def command(self, packet: bytes):
        # An acknowledgement, not a request: it must not use up a ticket.
        if accepted := ACCEPTED.fullmatch(packet):
            self.accept(int(accepted[1]))
            return
        # Nor are these: they belong to a request already made, or to the layout.
        if action := APPROVAL_ACTION.fullmatch(packet):
            self.act_on_approval(action[1], int(action[2]))
            return
        if packet in (b"W\t0", b"W\t1"):
            if self.theater is not None:
                # A failed save leaves the choice standing for this run only.
                with contextlib.suppress(Exception):
                    self.theater.save(packet == b"W\t1")
            return
        if packet == b"C":
            await self.cancel("catalog", "media")
            return
        if packet == b"H\tactive":
            # A replacement is pending: awaiting anything here would hold up its requests.
            self.stop_active()
            return
        if packet == b"H":
            # Playback stopped: an idle relay would otherwise never notice.
            await self.cancel("media")
            await self.stop_relays()
            return
        if packet == b"Z":
            await self.reset("catalog", "media")
            return
        try:
            found = COMMAND.fullmatch(packet.decode())
        except UnicodeDecodeError:
            return
        if not found or int(found[2]) <= self.ticket:
            return
        verb, argument = found[1], found[3]
        self.ticket = ticket = int(found[2])
        if not valid_argument(verb, argument) or (verb == "P" and argument not in self.keys):
            self.send("E", ticket, "invalid")
        elif verb == "P":
            self.remember(argument)
            await self.cancel("media")
            self.start("media", ticket, self.play, ticket, argument)
        elif verb != "S" and self.signing_out():
            # A second account helper could race the deletion.
            self.send("E", ticket, "failed")
        elif verb == "O":
            await self.reset("catalog", "media")
            # Its own lane: a hangup is still noticed, and no later request cancels it.
            self.start("logout", ticket, self.logout, ticket)
        else:
            # Signing in, or coming from signed out, carries nothing over.
            if verb == "A" or (verb != "S" and not self.login):
                await self.reset("catalog", "media")
            else:
                await self.cancel("catalog", "media")
            self.start("catalog", ticket, self.catalog, verb, ticket, argument or "")

    def signing_out(self) -> bool:
        task = self.jobs.get("logout")
        return task is not None and not task.done()

    def start(self, lane, ticket, work, *arguments):
        self.jobs[lane] = asyncio.create_task(self.job(ticket, work, *arguments))

    async def cancel(self, *lanes):
        tasks = [self.jobs.pop(lane) for lane in lanes if lane in self.jobs]
        for task in tasks:
            task.cancel()
        if "media" in lanes:
            self.discard_offer()
        if "catalog" in lanes:
            self.end_approval()
        # The old helpers must be gone before anything replaces them.
        await self.settle(tasks)

    async def settle(self, tasks=()):
        waiting = {*tasks, *self.stopping}
        if waiting:
            await asyncio.wait(waiting)

    def act_on_approval(self, action: bytes, ticket: int):
        approval = self.approval
        if approval is None or approval.ticket != ticket or not approval.code:
            return
        if action == b"Y":
            reply, callback = "Y", self.mock_copy
        # The page is opened once unprompted; only asking to open it again repeats that.
        elif action == (b"G" if approval.opened else b"J"):
            reply, callback = "J", self.activate
            approval.opened = True
        else:
            return
        pending = approval.jobs.get(reply)
        if pending is None or pending.done():
            approval.jobs[reply] = asyncio.create_task(self.use_code(approval, reply, callback))

    async def use_code(self, approval: Approval, reply: str, callback: CodeAction | None):
        done = False
        if callback is not None:
            # A failure's text could quote the code, so only the outcome leaves here.
            with contextlib.suppress(Exception):
                done = await callback(approval.code) is True
        # A callback may swallow its cancellation; its late result is still dropped.
        if self.approval is approval:
            self.send(reply, approval.ticket, int(done))

    def end_approval(self, ticket: int | None = None):
        """Discard the code and abandon whatever is still acting on it."""
        approval = self.approval
        if approval is None or ticket not in (None, approval.ticket):
            return
        self.approval, approval.code = None, ""
        for job in approval.jobs.values():
            job.cancel()
            self.stopping.add(job)
            job.add_done_callback(self.stopping.discard)

    def accept(self, ticket: int):
        """The player has loaded this stream, so the one before it can end."""
        if self.offered and self.offered[0] == ticket:
            if self.relay is not None:
                self.report("replaced")
            self.retire(self.relay)
            self.relay, self.offered = self.offered[1], None
            self.report("accepted")

    def discard_offer(self):
        if self.offered:
            self.report("dropped")
            self.retire(self.offered[1])
            self.offered = None

    def retire(self, process):
        # A task of its own, so that cancelling whoever waits cannot skip the cleanup.
        if process is not None:
            task = asyncio.create_task(stop_live(process))
            self.stopping.add(task)
            task.add_done_callback(self.stopping.discard)

    def report(self, status: str):
        """A status line for the owner to share: fixed words only, never request or helper text."""
        if self.diagnose:
            with contextlib.suppress(OSError, ValueError):
                sys.stderr.write(f"blood-video relay={status}\n")
                sys.stderr.flush()

    def watch(self, process):
        task = asyncio.create_task(self.watch_exit(process))
        self.watchers.add(task)
        task.add_done_callback(self.watchers.discard)

    async def watch_exit(self, process):
        status = await process.wait()
        # A relay retired on purpose is in neither place by the time it exits.
        if self.offered and self.offered[1] is process:
            phase = "exit-before-accept"
        elif self.relay is process:
            phase = "exit-active"
        else:
            return
        self.report(f"{phase} result={'error' if status else 'clean'}")

    async def reset(self, *lanes):
        """Forget the account: its jobs, relays, playable keys and files."""
        try:
            await self.cancel(*lanes)
        finally:
            # Also when cancelled mid-wait, or the old account would stay usable.
            self.keys.clear()
            self.login = ""
            self.plays.clear()
            for path in self.media.iterdir():
                path.unlink(missing_ok=True)
            await self.stop_relays()

    def stop_active(self):
        """End only the accepted stream; one still pending or offered is left alone."""
        if self.relay is not None:
            self.report("stopped")
        self.retire(self.relay)
        self.relay = None

    async def stop_relays(self):
        self.discard_offer()
        self.stop_active()
        await self.settle()

    async def job(self, ticket, work, *arguments):
        try:
            await work(*arguments)
        except ProviderError as error:
            self.send("E", ticket, error.code if error.code in CODES else "failed")
        except TimeoutError:
            self.send("E", ticket, "timeout")
        except Exception:
            # Exception text is never forwarded: it can name paths, URLs or accounts.
            self.send("E", ticket, "failed")

    def send(self, *columns, rows=(), descriptor=None):
        # A cancelled job's late results belong to a request the player has replaced.
        if asyncio.current_task().cancelling():
            return
        lines = ["\t".join(map(str, columns)), *("\t".join(row) for row in rows)]
        packet = "\n".join(lines).encode()
        try:
            if descriptor is None:
                self.link.send(packet)
            else:
                socket.send_fds(self.link, [packet], [descriptor])
        except OSError:
            # A player that cannot take a reply is treated as gone.
            with contextlib.suppress(OSError):
                self.link.shutdown(socket.SHUT_RDWR)

    def remember(self, key: str):
        self.keys.pop(key, None)
        self.keys[key] = None
        if len(self.keys) > KEYS:
            del self.keys[next(iter(self.keys))]

    def write(self, name: str, data: bytes) -> Path:
        part, path = self.media / ".part", self.media / name
        part.unlink(missing_ok=True)
        descriptor = os.open(part, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
        with open(descriptor, "wb") as file:
            file.write(data)
        os.replace(part, path)
        return path

    async def catalog(self, verb: str, ticket: int, query: str):
        for path in self.media.glob("t*.bgra"):
            path.unlink(missing_ok=True)
        if verb == "S":
            prefix = "youtube:"
            items = await search(self.tools, ticket, query)
        else:
            prefix = "twitch:"
            if verb == "A":
                self.approval = Approval(ticket)
            try:
                try:
                    login, items = await twitch_feed(self.tools, verb, query, partial(self.device, ticket))
                finally:
                    # Approved, refused or abandoned: the code has no further use.
                    self.end_approval(ticket)
            except ProviderError as error:
                if error.code in ACCOUNT_LOST:
                    await self.reset("media")
                raise
            if login and not LOGIN.fullmatch(login):
                self.send("E", ticket, "failed")
                return
            # A lost or changed identity leaves no keys or streams to the next.
            if not login or (self.login and login != self.login):
                await self.reset("media")
            self.login = login
            if not login:
                self.send("O", ticket)
                return
        items = [item for item in items if item.key.startswith(prefix) and KEY.fullmatch(item.key)][:ROWS]
        for item in items:
            self.remember(item.key)
        if verb != "S":
            self.send("U", ticket, self.login)
        rows = [(item.key, item.title, item.author, item.duration, item.metadata) for item in items]
        self.send("R", ticket, rows=rows)
        gate = asyncio.Semaphore(3)
        async with asyncio.TaskGroup() as group:
            for ordinal, item in enumerate(items):
                if item.thumbnail:
                    group.create_task(self.poster(gate, ticket, ordinal, item))

    async def poster(self, gate: asyncio.Semaphore, ticket: int, ordinal: int, item):
        async with gate:
            # A missing poster leaves its card blank and must not fail the others.
            with contextlib.suppress(Exception):
                pixels = await thumbnail(self.tools, item)
                if len(pixels) == THUMBNAIL:
                    self.write(f"t{ticket}-{ordinal}.bgra", pixels)
                    self.send("T", ticket, ordinal, item.key)

    async def device(self, ticket: int, code: str):
        if DEVICE_CODE.fullmatch(code):
            if self.approval and self.approval.ticket == ticket:
                self.approval.code = code
            self.send("D", ticket, code)

    async def logout(self, ticket: int):
        # It returns only once signed out; any other outcome raises.
        await twitch_feed(self.tools, "O", "", partial(self.device, ticket))
        self.send("O", ticket)

    async def play(self, ticket: int, key: str):
        if key.startswith("youtube:"):
            data = await resolve(self.tools, key)
            # The clip before this one stays until the player has had time to switch.
            while len(self.plays) > 1:
                self.plays.pop(0).unlink(missing_ok=True)
            self.plays.append(self.write(f"play-{ticket}.mp4", data))
            self.send("V", ticket, key)
            await self.stop_relays()
        else:
            self.report("starting")
            try:
                process, descriptor = await open_live(self.tools, key)
            except asyncio.CancelledError:
                self.report("cancelled")
                raise
            except RelayEnded:
                self.report("no-payload")
                raise
            except Exception as error:
                timed_out = isinstance(error, ProviderError) and error.code == "timeout"
                self.report("timeout" if timed_out else "failed")
                raise
            # The current stream stays until the player says it has switched.
            self.offered = ticket, process
            self.report("data")
            if self.diagnose:
                self.watch(process)
            try:
                self.send("L", ticket, key, descriptor=descriptor)
            finally:
                os.close(descriptor)


def run_session(session: Session, closing: threading.Event):
    try:
        asyncio.run(session.serve(closing))
    except Exception:
        # A traceback could carry account or request data.
        print("run: the provider session stopped; restart the player", file=sys.stderr)
    finally:
        with contextlib.suppress(OSError):
            session.link.shutdown(socket.SHUT_RDWR)


@contextlib.contextmanager
def provider_session(
    home: Path, tools: Tools, *,
    activate: CodeAction | None = None, mock_copy: CodeAction | None = None, theater=None,
):
    """Yields the player's socket end for pass_fds. The session owns it: callers must not close it.

    `activate` opens the sign-in approval page and `mock_copy` stands in for a clipboard; both take
    the device code. `theater` stores one bit through `load()` and `save(enabled)`.
    """
    media = home / "media"
    media.mkdir(mode=0o700)
    try:
        ours, theirs = socket.socketpair(socket.AF_UNIX, socket.SOCK_SEQPACKET)
        with ours, theirs:
            ours.setblocking(False)
            peer = theirs.detach()
            try:
                closing = threading.Event()
                session = Session(
                    ours, peer, media, tools,
                    activate=activate, mock_copy=mock_copy, theater=theater,
                )
                thread = threading.Thread(target=run_session, args=(session, closing), name="providers")
                thread.start()
                try:
                    yield peer
                finally:
                    closing.set()
                    with contextlib.suppress(OSError):
                        ours.shutdown(socket.SHUT_RDWR)
                    # Every helper wait is bounded, and leaving early would orphan one.
                    thread.join()
            finally:
                os.close(peer)
    finally:
        shutil.rmtree(media, ignore_errors=True)
