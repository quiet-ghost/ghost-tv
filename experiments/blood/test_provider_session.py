"""Offline checks of the provider broker over its private socket, with stub helpers only."""

import contextlib
import dataclasses
import fcntl
import os
import socket
import stat
import time
import unittest

from provider_session import provider_session
from test_provider import CANARY, CLIP, MP4, SAFE_CODES, Offline, captured_output, gone

LIMIT = 24576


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


class Broker(Offline, unittest.TestCase):
    def setUp(self):
        super().setUp()
        self.home = self.root / "home"
        self.home.mkdir(mode=0o700)

    @contextlib.contextmanager
    def session(self, tools=None):
        with provider_session(self.home, tools or self.tools) as descriptor:
            player = Player(self, descriptor)
            try:
                yield player
            finally:
                player.close()

    def media_files(self):
        return sorted(path.name for path in (self.home / "media").rglob("*") if not path.is_dir())

    def search(self, player, ticket=1, query="local"):
        player.send(f"S\t{ticket}\t{query}")
        rows, _none, _earlier = player.until("R")
        self.assertEqual(rows.split("\n")[0], f"R\t{ticket}")
        return rows.split("\n")[1:]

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


if __name__ == "__main__":
    unittest.main()
