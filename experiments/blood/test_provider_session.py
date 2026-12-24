"""Offline checks of the provider broker over its private socket, with stub helpers only."""

import asyncio
import contextlib
import dataclasses
import fcntl
import os
import signal
import socket
import stat
import threading
import time
import unittest
from unittest import mock

from provider_session import provider_session
from provider_tools import ProviderError
from test_provider import CANARY, CLIP, MP4, SAFE_CODES, Offline, captured_output, gone

LIMIT = 24576
CODE = "WAIT-0001"


class Player:
    """The player's end of the socket. Every reply is checked against the framing rules."""

    def __init__(self, case, descriptor):
        self.case = case
        self.sock = socket.socket(fileno=os.dup(descriptor))

    def close(self):
        self.sock.close()

    def send(self, packet):
        self.sock.settimeout(4)
        self.sock.send(packet if isinstance(packet, bytes) else packet.encode())

    def receive(self, timeout):
        self.sock.settimeout(timeout)
        data, descriptors, flags, _address = socket.recv_fds(self.sock, 65536, 4)
        self.case.assertTrue(data, "the broker closed the socket")
        self.case.assertLessEqual(len(data), LIMIT)
        self.case.assertFalse(data.endswith((b"\n", b"\x00")))
        self.case.assertFalse(flags & (socket.MSG_TRUNC | socket.MSG_CTRUNC))
        text = data.decode()
        if not text.startswith("L\t") and descriptors:
            for descriptor in descriptors:
                os.close(descriptor)
            self.case.fail("only a live reply may carry a descriptor")
        return text, descriptors

    def until(self, kind, timeout=10.0):
        """The next reply of `kind`, its descriptors, and the replies that came before it."""
        earlier = []
        deadline = time.monotonic() + timeout
        while True:
            text, descriptors = self.receive(max(0.01, deadline - time.monotonic()))
            if text.partition("\t")[0] == kind:
                return text, descriptors, earlier
            self.case.assertFalse(descriptors, "unexpected live reply")
            earlier.append(text)

    def quiet(self, seconds=0.6):
        replies = []
        deadline = time.monotonic() + seconds
        while (left := deadline - time.monotonic()) > 0:
            with contextlib.suppress(TimeoutError):
                text, descriptors = self.receive(left)
                for descriptor in descriptors:
                    os.close(descriptor)
                replies.append(text)
        return replies


class BrokerCase(Offline, unittest.TestCase):
    def setUp(self):
        super().setUp()
        self.home = self.root / "home"
        self.home.mkdir(mode=0o700)

    @contextlib.contextmanager
    def session(self, tools=None, **injected):
        with provider_session(self.home, tools or self.tools, **injected) as descriptor:
            player = Player(self, descriptor)
            try:
                yield player
            finally:
                player.close()

    def search(self, player, ticket=1, query="local"):
        player.send(f"S\t{ticket}\t{query}")
        rows, _none, _earlier = player.until("R")
        self.assertEqual(rows.split("\n")[0], f"R\t{ticket}")
        return rows.split("\n")[1:]


class Broker(BrokerCase):
    def media_files(self):
        return sorted(path.name for path in (self.home / "media").rglob("*") if not path.is_dir())

    def thumbnails(self, player, ticket, count):
        ordinals = {}
        while len(ordinals) < count:
            packet, _none, _earlier = player.until("T")
            _kind, got, ordinal, key = packet.split("\t")
            self.assertEqual(got, str(ticket))
            self.assertNotIn(ordinal, ordinals)
            ordinals[ordinal] = key
        return ordinals

    def assert_error(self, packet, ticket, codes=SAFE_CODES):
        kind, got, code = packet.split("\t")
        self.assertEqual((kind, got), ("E", str(ticket)))
        self.assertIn(code, codes)

    def assert_dead(self, pids):
        for pid in pids:
            self.assertTrue(gone(pid), "a helper is still running")

    def test_the_descriptor_is_one_end_of_a_seqpacket_pair_and_nothing_starts(self):
        with provider_session(self.home, self.tools) as descriptor:
            with socket.socket(fileno=os.dup(descriptor)) as end:
                self.assertEqual((end.family, end.type), (socket.AF_UNIX, socket.SOCK_SEQPACKET))
                self.assertFalse(end.getsockopt(socket.SOL_SOCKET, socket.SO_ACCEPTCONN))
            time.sleep(0.3)
        self.assertEqual(self.calls(), [])
        with self.assertRaises(OSError):
            os.fstat(descriptor)

    def test_search_then_thumbnails_then_play(self):
        with self.session() as player:
            rows = self.search(player)
            self.assertEqual([row.split("\t")[0] for row in rows], [f"youtube:DemoClip00{n}" for n in (1, 2, 3)])
            self.assertEqual({len(row.split("\t")) for row in rows}, {5})
            ordinals = self.thumbnails(player, 1, 3)
            self.assertEqual(ordinals, {str(n): rows[n].split("\t")[0] for n in range(3)})
            for ordinal in ordinals:
                path = self.home / f"media/t1-{ordinal}.bgra"
                self.assertEqual(path.stat().st_size, 448 * 252 * 4)
                self.assertFalse(path.is_symlink())
            player.send(f"P\t2\t{CLIP}")
            ready, _none, _earlier = player.until("V")
            self.assertEqual(ready, f"V\t2\t{CLIP}")
            self.assertEqual((self.home / "media/play-2.mp4").read_bytes(), MP4)
            for name in self.media_files():
                self.assertRegex(name, r"^(t1-[0-7]\.bgra|play-2\.mp4)$")
            self.assertEqual((self.home / "media").stat().st_mode & 0o077, 0)
        self.assertEqual(self.media_files() if (self.home / "media").exists() else [], [])

    def test_keys_that_were_never_listed_are_not_resolved(self):
        with self.session() as player:
            player.send(f"P\t1\t{CLIP}")
            replies = player.quiet()
            self.search(player, 2)
            player.send("P\t3\tyoutube:NeverShown1")
            replies += player.quiet()
            player.send("P\t4\ttwitch:neverlisted")
            replies += player.quiet()
        self.assertFalse([reply for reply in replies if reply.startswith(("V\t", "L\t"))])
        self.assertEqual(self.calls("resolver") + self.calls("streamlink"), [])

    def test_malformed_requests_start_nothing_and_do_not_end_the_session(self):
        # An empty packet is left out: it reads the same as a hangup.
        framing = (
            b"S", b"X\t1\tq", b"S\t0\tq", b"S\t-1\tq", b"S\t+1\tq", b"S\t1.0\tq", b"S\t100000000\tq",
            b"S\t\xd9\xa1\tq", b"S\tabc\tq", b"C\textra", b"Z\t1", b"S\t1\t" + b"x" * 30000,
        )
        # Each gets its own ticket, so none is dropped merely for being stale.
        arguments = (
            (b"S", None), (b"S", b""), (b"S", b"   "), (b"S", b"a\nb"), (b"S", b"a\x00"), (b"S", b"a\tb"),
            (b"S", b"q\n"), (b"S", b"\xff\xfe"), (b"S", b"a\x1bb"), (b"S", "a\u202eb".encode()),
            (b"S", b"x" * 201), (b"S", ("\U0001F600" * 101).encode()), (b"P", b"youtube:short"),
            (b"P", b"file:/etc/hostname"), (b"A", b"extra"), (b"F", b"extra"), (b"Q", b""),
        )
        with self.session() as player:
            for packet in framing:
                player.send(packet)
            for ticket, (verb, argument) in enumerate(arguments, 1):
                tail = b"" if argument is None else b"\t" + argument
                player.send(verb + b"\t" + str(ticket).encode() + tail)
            for reply in player.quiet():
                self.assertTrue(reply.startswith("E\t"), "a malformed request got a result")
            self.assertEqual(self.calls(), [])
            self.assertEqual(len(self.search(player, 500)), 3)

    def test_tickets_must_increase(self):
        with self.session() as player:
            self.search(player, 5)
            self.thumbnails(player, 5, 3)
            player.send("S\t5\tlocal")
            player.send("S\t4\tlocal")
            self.assertFalse([reply for reply in player.quiet() if reply.startswith("R\t")])
        self.assertEqual(len(self.calls("worker")), 1)

    def test_failures_are_fixed_codes_without_provider_text(self):
        with captured_output() as output, self.session() as player:
            for ticket, query, codes in (
                (1, "blocked", {"blocked", "auth", "failed"}), (2, "failed", {"failed", "offline", "tool"}),
            ):
                player.send(f"S\t{ticket}\t{query}")
                packet, _none, earlier = player.until("E")
                self.assertEqual(earlier, [])
                self.assert_error(packet, ticket, codes)
            self.assertEqual(self.search(player, 3, "empty"), [])
        self.assertNotIn(CANARY.encode(), output[0])

    def test_a_missing_tool_is_reported_not_guessed(self):
        tools = dataclasses.replace(self.tools, worker=(), twitch=())
        with self.session(tools) as player:
            for ticket, packet in ((1, "S\t1\tlocal"), (2, "A\t2"), (3, "F\t3")):
                player.send(packet)
                reply, _none, _earlier = player.until("E")
                self.assert_error(reply, ticket, {"tool"})
        self.assertEqual(self.calls(), [])

    def test_a_newer_search_replaces_the_pending_one(self):
        with self.session() as player:
            player.send("S\t1\tslow")
            self.wait_until(self.grandchildren)
            pids = self.helper_pids()
            player.send("S\t2\tlocal")
            _rows, _none, earlier = player.until("R")
            self.assertEqual(earlier, [])
            self.assert_dead(pids)
            self.assertEqual({reply.split("\t")[1] for reply in player.quiet()} - {"2"}, set())

    def test_cancel_stops_pending_work_without_a_reply(self):
        with self.session() as player:
            player.send("S\t1\tslow")
            self.wait_until(self.grandchildren)
            player.send("C")
            self.assert_dead(self.helper_pids())
            self.assertEqual(player.quiet(), [])

    def test_play_replaces_pending_play_only(self):
        with self.session() as player:
            self.search(player)
            self.thumbnails(player, 1, 3)
            player.send("S\t2\tslow")
            self.wait_until(self.grandchildren)
            catalog = self.calls("worker")[-1]["pid"]
            self.control("resolver", "hang")
            player.send(f"P\t3\t{CLIP}")
            self.wait_until(lambda: len(self.grandchildren()) == 2)
            first = self.calls("resolver")[0]["pid"]
            self.release("resolver", "hang")
            player.send("P\t4\tyoutube:DemoClip002")
            ready, _none, earlier = player.until("V")
            self.assertEqual((ready, earlier), ("V\t4\tyoutube:DemoClip002", []))
            self.assertTrue(gone(first))
            self.assertFalse(gone(catalog, 0), "playing cancelled the pending search")

    def test_a_dead_player_or_an_ended_session_leaves_no_helpers(self):
        with self.session() as player:
            player.send("S\t1\tslow")
            self.wait_until(self.grandchildren)
            player.sock.shutdown(socket.SHUT_RDWR)
            self.assert_dead(self.helper_pids())
        (self.stubs / "grandchildren").unlink()
        started = time.monotonic()
        with self.session() as player:
            player.send("S\t1\tslow")
            self.wait_until(self.grandchildren)
        self.assertLess(time.monotonic() - started, 12)
        self.assert_dead(self.helper_pids())

    def test_rows_and_parallel_thumbnail_jobs_are_capped(self):
        self.control("fetcher", "delay", b"0.3")
        with self.session() as player:
            rows = self.search(player, 1, "many")
            self.assertEqual(len(rows), 8)
            self.assertEqual(set(self.thumbnails(player, 1, 8)), {str(n) for n in range(8)})
        peaks = [int(value) for value in (self.stubs / "peaks").read_text().split()]
        self.assertLessEqual(max(peaks), 3)
        self.assertEqual(len(peaks), 8)

    def sign_in(self, player, ticket=1):
        player.send(f"A\t{ticket}")
        rows, _none, earlier = player.until("R")
        self.assertEqual(earlier, [f"D\t{ticket}\tABCD-EFGH", f"U\t{ticket}\tfixture"])
        self.assertEqual([row.split("\t")[0] for row in rows.split("\n")[1:]],
                         ["twitch:localone", "twitch:localtwo"])
        self.assertEqual({row.split("\t")[3] for row in rows.split("\n")[1:]}, {"LIVE"})
        self.thumbnails(player, ticket, 2)

    def live(self, player, ticket, login, accept=True):
        player.send(f"P\t{ticket}\ttwitch:{login}")
        ready, descriptors, _earlier = player.until("L")
        try:
            self.assertEqual(ready, f"L\t{ticket}\ttwitch:{login}")
            self.assertEqual(len(descriptors), 1)
            self.assertTrue(stat.S_ISFIFO(os.fstat(descriptors[0]).st_mode))
            self.assertEqual(fcntl.fcntl(descriptors[0], fcntl.F_GETFL) & os.O_ACCMODE, os.O_RDONLY)
            self.assertEqual(os.read(descriptors[0], 1), b"G")
        finally:
            for descriptor in descriptors:
                os.close(descriptor)
        if accept:
            player.send(f"K\t{ticket}")
        return self.calls("streamlink")[-1]["pid"]

    def test_live_playback_survives_browsing_and_stops_on_replacement_and_reset(self):
        with self.session() as player:
            self.sign_in(player)
            first = self.live(player, 2, "localone")
            player.send("B\t3")
            player.until("R")
            player.send("C")
            player.quiet(0.3)
            self.assertFalse(gone(first, 0), "browsing stopped the current stream")
            second = self.live(player, 4, "localtwo")
            self.assertTrue(gone(first))
            player.send("Z")
            self.assertTrue(gone(second))
            self.wait_until(lambda: self.media_files() == [])
            self.assertFalse([reply for reply in player.quiet() if reply.startswith("L\t")])

    def test_logout_stops_the_stream_and_forgets_the_channels(self):
        with self.session() as player:
            self.sign_in(player)
            relay = self.live(player, 2, "localone")
            player.send("O\t3")
            packet, _none, _earlier = player.until("O")
            self.assertEqual(packet, "O\t3")
            self.assertTrue(gone(relay))
            player.send("P\t4\ttwitch:localtwo")
            self.assertFalse([reply for reply in player.quiet() if reply.startswith("L\t")])
        self.assertEqual(len(self.calls("streamlink")), 1)

    def test_logout_cancels_a_waiting_sign_in(self):
        self.control("twitch", "hang")
        self.control("twitch", "head", b'{"state":"device","code":"WAIT-0001"}\n')
        with self.session() as player:
            player.send("A\t1")
            code, _none, earlier = player.until("D")
            self.assertEqual((code, earlier), ("D\t1\tWAIT-0001", []))
            self.wait_until(self.grandchildren)
            pids = self.helper_pids()
            self.release("twitch", "hang")
            player.send("O\t2")
            packet, _none, earlier = player.until("O")
            self.assertEqual((packet, earlier), ("O\t2", []))
            self.assert_dead(pids)
            self.assertEqual(player.quiet(), [])

    def test_no_saved_sign_in_is_signed_out_and_a_failed_logout_is_not_success(self):
        with self.session() as player:
            self.control("twitch", "reply", b'{"state":"signedout"}\n')
            player.send("F\t1")
            packet, _none, earlier = player.until("O")
            self.assertEqual((packet, earlier), ("O\t1", []))
            self.control("twitch", "reply", b'{"state":"error","code":"vault"}\n')
            player.send("O\t2")
            packet, _none, earlier = player.until("E")
            self.assertEqual(earlier, [])
            self.assert_error(packet, 2, {"vault"})

    def assert_unlisted(self, player, ticket, key):
        player.send(f"P\t{ticket}\t{key}")
        packet, _none, _earlier = player.until("E")
        self.assert_error(packet, ticket, {"invalid"})

    def pending_live(self, player, ticket, login):
        """A play request whose relay never produces data."""
        relays, children = len(self.calls("streamlink")), len(self.grandchildren())
        self.control("streamlink", "hang")
        player.send(f"P\t{ticket}\ttwitch:{login}")
        self.wait_until(lambda: len(self.grandchildren()) > children)
        self.release("streamlink", "hang")
        return [self.calls("streamlink")[relays]["pid"], self.grandchildren()[-1]]

    def test_stop_ends_streams_but_not_the_listing_or_its_keys(self):
        with self.session() as player:
            self.sign_in(player)
            current = self.live(player, 2, "localone")
            self.control("twitch", "hang")
            player.send("B\t3")
            self.wait_until(self.grandchildren)
            listing = self.calls("twitch")[-1]["pid"]
            self.release("twitch", "hang")
            pending = self.pending_live(player, 4, "localtwo")
            player.send("H")
            self.assert_dead([current, *pending])
            self.assertFalse(gone(listing, 0), "stopping playback cancelled the listing")
            player.send("C")
            self.assert_dead([listing])
            again = self.live(player, 5, "localone")
            player.send("H")
            self.assert_dead([again])
            self.assertEqual(player.quiet(), [])

    def test_cancelling_a_pending_stream_keeps_the_current_one(self):
        with self.session() as player:
            self.sign_in(player)
            current = self.live(player, 2, "localone")
            pending = self.pending_live(player, 3, "localtwo")
            player.send("C")
            self.assert_dead(pending)
            self.assertFalse(gone(current, 0), "cancel stopped the current stream")
            self.assertEqual(player.quiet(), [])

    def test_retiring_the_current_stream_leaves_the_pending_one_until_cancelled(self):
        with self.session() as player:
            self.sign_in(player)
            current = self.live(player, 2, "localone")
            pending = self.pending_live(player, 3, "localtwo")
            player.send("H\tactive")
            self.assert_dead([current])
            for pid in pending:
                self.assertFalse(gone(pid, 0), "the replacement was stopped too")
            player.send("C")
            self.assert_dead(pending)
            self.assertEqual(player.quiet(), [])

    def test_a_failed_replacement_does_not_leave_the_retired_stream_running(self):
        with self.session() as player:
            self.sign_in(player)
            current = self.live(player, 2, "localone")
            pending = self.pending_live(player, 3, "localtwo")
            player.send("H\tactive")
            os.kill(pending[0], signal.SIGKILL)
            packet, _none, earlier = player.until("E")
            self.assertEqual(earlier, [])
            self.assert_error(packet, 3)
            self.assert_dead([current, *pending])

    def test_an_offered_stream_survives_retiring_the_current_one(self):
        with self.session() as player:
            self.sign_in(player)
            current = self.live(player, 2, "localone")
            offered = self.live(player, 3, "localtwo", accept=False)
            player.send("H\tactive")
            self.assert_dead([current])
            self.assertFalse(gone(offered, 0), "the offered stream was stopped")
            player.send("K\t3")
            # Cancel discards an offer, so surviving it shows the acknowledgement took.
            player.send("C")
            self.assertEqual(player.quiet(), [])
            self.assertFalse(gone(offered, 0), "the offered stream was not accepted")
            player.send("H")
            self.assert_dead([offered])

    def test_cancelling_a_delivered_but_unaccepted_stream_keeps_the_current_one(self):
        with self.session() as player:
            self.sign_in(player)
            current = self.live(player, 2, "localone")
            offered = self.live(player, 3, "localtwo", accept=False)
            self.assertFalse(gone(current, 0), "the current stream ended before the switch")
            player.send("C")
            self.assert_dead([offered])
            player.send("K\t3")
            self.assertEqual(player.quiet(), [])
            self.assertFalse(gone(current, 0), "cancel stopped the current stream")

    def test_only_the_matching_acknowledgement_switches_streams(self):
        with self.session() as player:
            self.sign_in(player)
            current = self.live(player, 2, "localone")
            replaced = self.live(player, 3, "localtwo", accept=False)
            offered = self.live(player, 4, "localtwo", accept=False)
            self.assert_dead([replaced])
            for packet in ("K\t2", "K\t3", "K\t99999999"):
                player.send(packet)
            self.assertEqual(player.quiet(), [])
            self.assertFalse(gone(current, 0), "a stale acknowledgement ended the current stream")
            player.send("K\t4")
            self.assert_dead([current])
            self.assertFalse(gone(offered, 0), "the accepted stream was stopped")
            # Acknowledgements leave the ticket sequence alone.
            last = self.live(player, 5, "localone", accept=False)
            player.send("H")
            self.assert_dead([offered, last])

    def test_signing_in_forgets_the_other_service_before_approval(self):
        with self.session() as player:
            self.search(player)
            self.thumbnails(player, 1, 3)
            self.control("twitch", "hang")
            player.send("A\t2")
            self.wait_until(self.grandchildren)
            self.assertEqual(self.media_files(), [])
            self.assert_unlisted(player, 3, CLIP)
        self.assertEqual(self.calls("resolver"), [])

    def test_signing_in_again_stops_the_old_stream_before_approval(self):
        with self.session() as player:
            self.sign_in(player)
            relay = self.live(player, 2, "localone")
            self.control("twitch", "hang")
            player.send("A\t3")
            self.assert_dead([relay])
            self.assert_unlisted(player, 4, "twitch:localone")

    def test_a_signed_out_restore_forgets_the_other_service(self):
        with self.session() as player:
            self.search(player)
            self.thumbnails(player, 1, 3)
            self.control("twitch", "reply", b'{"state":"signedout"}\n')
            player.send("F\t2")
            player.until("O")
            self.assertEqual(self.media_files(), [])
            self.assert_unlisted(player, 3, CLIP)
        self.assertEqual(self.calls("resolver"), [])

    def test_a_lost_or_changed_account_takes_its_streams_and_keys_with_it(self):
        replies = (
            (b'{"state":"signedout"}\n', "O"),
            (b'{"state":"error","code":"auth"}\n', "E"),
            (b'{"state":"error","code":"expired"}\n', "E"),
            (b'{"state":"ready","login":"someoneelse","videos":[]}\n', "R"),
        )
        for reply, kind in replies:
            with self.subTest(kind=kind, reply=reply), self.session() as player:
                self.sign_in(player)
                relay = self.live(player, 2, "localone")
                self.control("twitch", "reply", reply)
                player.send("B\t3")
                player.until(kind)
                self.release("twitch", "reply")
                self.assert_dead([relay])
                self.assert_unlisted(player, 4, "twitch:localone")

    def test_a_hanging_logout_survives_requests_and_dies_with_the_player(self):
        with self.session() as player:
            self.control("twitch", "hang")
            player.send("O\t1")
            self.wait_until(self.grandchildren)
            pids = [self.calls("twitch")[-1]["pid"], *self.grandchildren()]
            for packet in ("C", "H", "Z"):
                player.send(packet)
            for ticket, verb in enumerate(("A", "F", "O"), 2):
                player.send(f"{verb}\t{ticket}")
                packet, _none, earlier = player.until("E")
                self.assertEqual(earlier, [])
                self.assert_error(packet, ticket, {"failed"})
            self.assertEqual(len(self.search(player, 5)), 3)
            self.assertFalse([reply for reply in player.quiet() if reply.startswith("O\t")])
            for pid in pids:
                self.assertFalse(gone(pid, 0), "a later request cancelled the logout")
            self.assertEqual(len(self.calls("twitch")), 1)
            player.sock.shutdown(socket.SHUT_RDWR)
            self.assert_dead(pids)

    def test_ending_the_session_reaps_a_hanging_logout(self):
        self.control("twitch", "hang")
        started = time.monotonic()
        with self.session() as player:
            player.send("O\t1")
            self.wait_until(self.grandchildren)
        self.assertLess(time.monotonic() - started, 12)
        self.assert_dead(self.helper_pids())

    def test_nothing_private_reaches_output_or_arguments(self):
        query = "private-" + CANARY
        for role in ("worker", "resolver", "fetcher", "twitch", "streamlink"):
            self.control(role, "stderr", CANARY.encode())
        with captured_output() as output, self.session() as player:
            self.search(player, 1, query)
            self.thumbnails(player, 1, 3)
            self.sign_in(player, 2)
            self.live(player, 3, "localone")
        for secret in (CANARY, "ABCD-EFGH", "fixture", "localone", "DemoClip", "://"):
            self.assertNotIn(secret.encode(), output[0])
        for entry in self.calls():
            self.assertNotIn(query, " ".join(entry["argv"]))
            self.assert_private(entry, vault=entry["role"] == "twitch")


class Diagnostics(BrokerCase):
    LINE = r"blood-video relay=[a-z-]+( result=(clean|error))?"
    sign_in, live, thumbnails = Broker.sign_in, Broker.live, Broker.thumbnails

    def statuses(self, output):
        lines = [line for line in output.decode().splitlines() if line.startswith("blood-video ")]
        for line in lines:
            self.assertRegex(line, f"^{self.LINE}$")
        for secret in (CANARY, "ABCD-EFGH", "fixture", "localone", "localtwo", "://"):
            self.assertNotIn(secret.encode(), output)
        return [line.partition("relay=")[2] for line in lines]

    def opted_in(self):
        return mock.patch.dict(os.environ, {"GTV_BLOOD_VIDEO_DIAG": "1"})

    def settle(self, player, ticket):
        """Returns once every earlier packet has been handled."""
        player.send(f"P\t{ticket}\tyoutube:NeverShown1")
        player.until("E")

    def test_a_relay_is_followed_from_start_to_stop(self):
        with captured_output() as output, self.opted_in(), self.session() as player:
            self.sign_in(player)
            first = self.live(player, 2, "localone")
            second = self.live(player, 3, "localtwo")
            self.wait_until(lambda: gone(first, 0))
            player.send("H")
            self.wait_until(lambda: gone(second, 0))
            self.assertEqual(player.quiet(), [])
        self.assertEqual(self.statuses(output[0]), [
            "starting", "data", "accepted", "starting", "data", "replaced", "accepted", "stopped",
        ])
        for entry in self.calls():
            self.assertNotIn("GTV_BLOOD_VIDEO_DIAG", entry["env"])

    def test_retiring_the_current_stream_reports_only_a_real_stop(self):
        with captured_output() as output, self.opted_in(), self.session() as player:
            self.sign_in(player)
            player.send("H\tactive")
            first = self.live(player, 2, "localone")
            second = self.live(player, 3, "localtwo", accept=False)
            player.send("H\tactive")
            player.send("H\tactive")
            self.wait_until(lambda: gone(first, 0))
            player.send("K\t3")
            player.send("H")
            self.wait_until(lambda: gone(second, 0))
            self.assertEqual(player.quiet(), [])
        self.assertEqual(self.statuses(output[0]), [
            "starting", "data", "accepted", "starting", "data", "stopped", "accepted", "stopped",
        ])

    def test_an_exit_is_told_apart_before_and_after_acceptance(self):
        for accept, phase in ((False, "exit-before-accept"), (True, "exit-active")):
            with self.subTest(phase=phase):
                with captured_output() as output, self.opted_in(), self.session() as player:
                    self.sign_in(player)
                    relay = self.live(player, 2, "localone", accept=accept)
                    self.settle(player, 3)
                    os.kill(relay, signal.SIGKILL)
                    player.quiet()
                statuses = self.statuses(output[0])
                self.assertEqual(statuses.count(f"{phase} result=error"), 1)
                self.assertEqual(sum(status.startswith("exit-") for status in statuses), 1)

    def test_a_relay_without_payload_or_cancelled_is_reported(self):
        with captured_output() as output, self.opted_in(), self.session() as player:
            self.sign_in(player)
            self.control("streamlink", "exit", b"1")
            self.control("streamlink", "stderr", CANARY.encode())
            player.send("P\t2\ttwitch:localone")
            player.until("E")
            self.release("streamlink", "exit")
            self.control("streamlink", "hang")
            player.send("P\t3\ttwitch:localtwo")
            self.wait_until(self.grandchildren)
            player.send("C")
            self.settle(player, 4)
        self.assertEqual(self.statuses(output[0]), ["starting", "no-payload", "starting", "cancelled"])

    def test_nothing_is_reported_without_the_exact_opt_in(self):
        for value in (None, "", "0", "true"):
            environment = {} if value is None else {"GTV_BLOOD_VIDEO_DIAG": value}
            with self.subTest(value=value), mock.patch.dict(os.environ, environment):
                with captured_output() as output, self.session() as player:
                    self.sign_in(player)
                    self.live(player, 2, "localone")
                    player.send("H")
                    self.assertEqual(player.quiet(), [])
                self.assertNotIn(b"blood-video", output[0])


class CodeCall:
    """Async stand-in for a platform callback. It keeps counts and outcomes, never the code."""

    def __init__(self, *results, held=False):
        self.results = list(results)
        self.matched = []
        self.cancelled = 0
        self.gate = threading.Event()
        if not held:
            self.gate.set()

    @property
    def count(self):
        return len(self.matched)

    async def __call__(self, code):
        self.matched.append(code == CODE)
        try:
            while not self.gate.is_set():
                await asyncio.sleep(0.01)
        except asyncio.CancelledError:
            self.cancelled += 1
            raise
        result = self.results.pop(0) if self.results else True
        if isinstance(result, Exception):
            raise result
        return result


class StubbornCall(CodeCall):
    async def __call__(self, code):
        try:
            return await super().__call__(code)
        except asyncio.CancelledError:
            return True


class SignInFeed:
    """Stands in for the account helper, so that approval happens exactly when a test says."""

    def __init__(self):
        self.code = CODE
        self.refusal = ""
        self.answered = threading.Event()

    async def __call__(self, tools, verb, query, on_device):
        if verb == "O":
            return "", []
        if verb == "A":
            await on_device(self.code)
            while not self.answered.is_set():
                await asyncio.sleep(0.01)
            if self.refusal:
                raise ProviderError(self.refusal)
        return "fixture", []


class Stored:
    """Stands in for the saved layout preference."""

    def __init__(self, enabled=False, broken=False):
        self.enabled, self.broken = enabled, broken
        self.saved = []

    def load(self):
        if self.broken:
            raise OSError(CANARY)
        return self.enabled

    def save(self, enabled):
        self.saved.append(enabled)
        if self.broken:
            raise OSError(CANARY)


class Approvals(BrokerCase):
    def setUp(self):
        super().setUp()
        self.feed = SignInFeed()
        patched = mock.patch("provider_session.twitch_feed", self.feed)
        patched.start()
        self.addCleanup(patched.stop)

    def await_code(self, player, ticket=1):
        player.send(f"A\t{ticket}")
        packet, _none, earlier = player.until("D")
        self.assertEqual((packet, earlier), (f"D\t{ticket}\t{CODE}", []))

    def ask(self, player, action, ticket=1):
        player.send(f"{action}\t{ticket}")
        packet, _none, earlier = player.until("Y" if action == "Y" else "J")
        self.assertEqual(earlier, [])
        return packet

    def try_all(self, player, ticket=1):
        for action in "JGY":
            player.send(f"{action}\t{ticket}")

    def test_the_page_opens_once_and_again_only_when_asked(self):
        opener = CodeCall(held=True)
        with self.session(activate=opener) as player:
            self.await_code(player)
            player.send("G\t1")
            self.assertEqual(player.quiet(0.3), [])
            self.assertEqual(opener.count, 0, "opened again before ever opening")
            for action in ("J", "J", "G"):
                player.send(f"{action}\t1")
            self.wait_until(lambda: opener.count)
            self.assertEqual(player.quiet(0.3), [])
            self.assertEqual(opener.count, 1)
            opener.gate.set()
            self.assertEqual(player.quiet(), ["J\t1\t1"])
            player.send("J\t1")
            self.assertEqual(player.quiet(0.3), [])
            self.assertEqual(self.ask(player, "G"), "J\t1\t1")
        self.assertEqual(opener.matched, [True, True])

    def test_without_platform_callbacks_every_request_is_refused(self):
        with self.session() as player:
            self.await_code(player)
            self.assertEqual(self.ask(player, "J"), "J\t1\t0")
            self.assertEqual(self.ask(player, "G"), "J\t1\t0")
            self.assertEqual(self.ask(player, "Y"), "Y\t1\t0")

    def test_a_failed_opening_can_be_retried_without_exposing_anything(self):
        opener = CodeCall(RuntimeError(CODE + CANARY), False, "yes")
        with captured_output() as output, self.session(activate=opener) as player:
            self.await_code(player)
            self.assertEqual(self.ask(player, "J"), "J\t1\t0")
            self.assertEqual(self.ask(player, "G"), "J\t1\t0")
            self.assertEqual(self.ask(player, "G"), "J\t1\t0")
            self.assertEqual(self.ask(player, "G"), "J\t1\t1")
        for secret in (CODE, CANARY):
            self.assertNotIn(secret.encode(), output[0])

    def test_copy_reaches_only_the_mock_and_does_not_hold_up_an_opening(self):
        opener, copier = CodeCall(), CodeCall(held=True)
        with self.session(activate=opener, mock_copy=copier) as player:
            self.await_code(player)
            player.send("Y\t1")
            player.send("Y\t1")
            self.assertEqual(self.ask(player, "J"), "J\t1\t1")
            copier.gate.set()
            self.assertEqual(player.quiet(), ["Y\t1\t1"])
            self.assertEqual(self.ask(player, "Y"), "Y\t1\t1")
        self.assertEqual((opener.matched, copier.matched), ([True], [True, True]))

    def test_stale_and_hostile_requests_do_nothing(self):
        opener, copier = CodeCall(), CodeCall()
        hostile = (
            b"J\t1", b"G\t1", b"Y\t1", b"J\t3", b"Y\t3", b"J\t0", b"J\t02", b"J\t100000000",
            b"J", b"J 2", b"j\t2", b"J\t2\n", b"Y\t2\textra", b"J\t2\thttps://example.invalid",
        )
        with self.session(activate=opener, mock_copy=copier) as player:
            self.try_all(player)
            self.await_code(player, 2)
            for packet in hostile:
                player.send(packet)
            self.assertEqual(player.quiet(), [])
            self.assertEqual((opener.count, copier.count), (0, 0))
            self.assertEqual(self.ask(player, "J", 2), "J\t2\t1")
            # Neither the requests above nor this one used up a ticket.
            self.search(player, 3, "empty")

    def test_a_code_that_was_never_delivered_is_not_used(self):
        self.feed.code = "not a code"
        opener, copier = CodeCall(), CodeCall()
        with self.session(activate=opener, mock_copy=copier) as player:
            player.send("A\t1")
            self.assertEqual(player.quiet(), [])
            self.try_all(player)
            self.assertEqual(player.quiet(), [])
        self.assertEqual((opener.count, copier.count), (0, 0))

    def test_leaving_a_sign_in_cancels_what_it_started(self):
        for leave in ("C", "Z", "S\t2\tempty", "O\t2", "A\t2"):
            opener, copier = CodeCall(held=True), CodeCall(held=True)
            with self.subTest(leave=leave), self.session(activate=opener, mock_copy=copier) as player:
                self.await_code(player)
                player.send("J\t1")
                player.send("Y\t1")
                self.wait_until(lambda: opener.count and copier.count)
                player.send(leave)
                self.wait_until(lambda: opener.cancelled and copier.cancelled)
                opener.gate.set()
                copier.gate.set()
                self.try_all(player)
                self.assertFalse([reply for reply in player.quiet() if reply.startswith(("J\t", "Y\t"))])
                self.assertEqual((opener.count, copier.count), (1, 1))

    def test_a_new_sign_in_opens_its_own_page(self):
        opener = CodeCall()
        with self.session(activate=opener) as player:
            self.await_code(player)
            self.assertEqual(self.ask(player, "J"), "J\t1\t1")
            self.await_code(player, 2)
            player.send("J\t1")
            player.send("G\t2")
            self.assertEqual(player.quiet(0.3), [])
            self.assertEqual(self.ask(player, "J", 2), "J\t2\t1")
        self.assertEqual(opener.count, 2)

    def test_hanging_up_or_ending_the_session_cancels_an_opening(self):
        for hang_up in (True, False):
            opener = CodeCall(held=True)
            with self.subTest(hang_up=hang_up):
                with self.session(activate=opener) as player:
                    self.await_code(player)
                    player.send("J\t1")
                    self.wait_until(lambda: opener.count)
                    if hang_up:
                        player.sock.shutdown(socket.SHUT_RDWR)
                        self.wait_until(lambda: opener.cancelled)
                self.assertEqual((opener.count, opener.cancelled), (1, 1))

    def test_approval_or_refusal_withdraws_the_code(self):
        for refusal, ending in (("", "R"), ("denied", "E")):
            self.feed.refusal = refusal
            self.feed.answered.clear()
            opener, copier = CodeCall(held=True), CodeCall()
            with self.subTest(ending=ending), self.session(activate=opener, mock_copy=copier) as player:
                self.await_code(player)
                player.send("J\t1")
                self.wait_until(lambda: opener.count)
                self.feed.answered.set()
                _packet, _none, earlier = player.until(ending)
                self.assertFalse([reply for reply in earlier if reply.startswith("J\t")])
                self.wait_until(lambda: opener.cancelled)
                opener.gate.set()
                self.try_all(player)
                self.assertEqual(player.quiet(), [])
                self.assertEqual((opener.count, copier.count), (1, 0))

    def test_a_result_that_outlives_its_cancellation_is_dropped(self):
        opener = StubbornCall(held=True)
        with self.session(activate=opener) as player:
            self.await_code(player)
            player.send("J\t1")
            self.wait_until(lambda: opener.count)
            player.send("C")
            self.assertEqual(player.quiet(), [])

    def test_playback_requests_leave_the_sign_in_waiting(self):
        opener = CodeCall(held=True)
        with self.session(activate=opener) as player:
            self.await_code(player)
            player.send("J\t1")
            self.wait_until(lambda: opener.count)
            player.send("H")
            player.send("P\t2\tyoutube:NeverShown1")
            player.until("E")
            opener.gate.set()
            self.assertEqual(player.quiet(), ["J\t1\t1"])
        self.assertEqual(opener.cancelled, 0)

    def test_a_saved_theater_layout_is_announced_once(self):
        with self.session(theater=Stored(True)) as player:
            self.assertEqual(player.receive(4), ("W\t1", []))
            self.await_code(player)
            player.send("Z")
            self.await_code(player, 2)
            self.assertEqual(player.quiet(), [])
        with self.session(theater=Stored(False)) as player:
            self.assertEqual(player.quiet(), [])

    def test_only_exact_layout_changes_are_saved_and_they_interrupt_nothing(self):
        stored, opener = Stored(), CodeCall(held=True)
        with self.session(activate=opener, theater=stored) as player:
            self.await_code(player)
            player.send("J\t1")
            self.wait_until(lambda: opener.count)
            for packet in ("W\t1", "W\t0", "W", "W\t2", "W\t01", "W\t1\t", "W\t1\n", "W 1"):
                player.send(packet)
            self.assertEqual(player.quiet(), [])
            opener.gate.set()
            self.assertEqual(player.quiet(), ["J\t1\t1"])
        self.assertEqual((stored.saved, opener.cancelled), ([True, False], 0))

    def test_a_missing_or_broken_preference_leaves_the_session_working(self):
        broken = Stored(broken=True)
        for stored in (None, broken):
            with captured_output() as output, self.session(theater=stored) as player:
                player.send("W\t1")
                self.assertEqual(self.search(player, 1, "empty"), [])
            self.assertNotIn(CANARY.encode(), output[0])
        self.assertEqual(broken.saved, [True])


if __name__ == "__main__":
    unittest.main()
