"""Drives the Twitch sign-in handoff to the browser and clipboard on the private Sway, all of it mocked.

The browser and the clipboard are callbacks that only count, and the account helper is a fixture
below. Nothing takes a screenshot, since the dialog shows an activation code.
"""

import asyncio
import time
from dataclasses import replace

from bench import BenchError, private_session
from demo_smoke import SIZE
from provider_smoke import PYTHON, SHIFT, case_home, helpers_alive, mocks, provider_player, spied
from smoke import KEY_DOWN, KEY_UP

# Below the launcher's 55 s, so a slow case fails with a message before the alarm cuts it off.
TOTAL_CAP = 48
# Past any step here, so only cancellation ends a held launch in a passing run.
HELD_CAP = 10
# The player publishes nothing for a browser or clipboard reply, so it is given time to apply one.
SETTLE = 0.3
TAB = 0xFF09
FIXTURE_CODE = "MOCK-CODE"

# The account helper. It shows the code until the harness writes a verdict, and `hold-code` keeps
# it from issuing one.
ACCOUNT_HELPER = f"""
import json, sys, time
from pathlib import Path

home = Path(sys.argv[1])
signed_in, hold_code, verdict = home / "signed-in", home / "hold-code", home / "verdict"


def emit(**message):
    print(json.dumps(message), flush=True)


def ready():
    row = dict(login="localone", title="Local orbit", author="Local One", metadata="Offline fixture",
               thumbnail=None)
    emit(state="ready", login="fixture", videos=[row])


def wait(done):
    limit = time.monotonic() + 15
    while not done():
        if time.monotonic() > limit:
            sys.exit(1)
        time.sleep(0.02)


operation = json.loads(sys.stdin.readline())["op"]
if operation == "logout":
    signed_in.unlink(missing_ok=True)
    emit(state="signedout")
elif operation == "login":
    wait(lambda: not hold_code.exists())
    emit(state="device", code="{FIXTURE_CODE}")
    wait(verdict.exists)
    answer = verdict.read_text()
    verdict.unlink()
    if answer == "approve":
        signed_in.touch()
        ready()
    else:
        emit(state="error", code=answer)
elif signed_in.exists():
    ready()
else:
    emit(state="signedout")
"""


class MockDesktop:
    """Stands in for the browser and the clipboard. It keeps counts, never what it was handed."""

    def __init__(self):
        self.opens = self.answered = self.copies = self.cancelled = self.unexpected = 0
        self.succeeds = True
        self.held = False

    async def activate(self, code: str) -> bool:
        self.opens += 1
        self.unexpected += code != FIXTURE_CODE
        limit = time.monotonic() + HELD_CAP
        try:
            while self.held and time.monotonic() < limit:
                await asyncio.sleep(0.02)
        except asyncio.CancelledError:
            self.cancelled += 1
            raise
        self.answered += 1
        return self.succeeds

    async def copy(self, code: str) -> bool:
        self.copies += 1
        self.unexpected += code != FIXTURE_CODE
        return self.succeeds


def tab(view, state=0):
    code = view.x11.XKeysymToKeycode(view.display, TAB)
    if not code:
        view.player.fail("the private X keymap has no Tab key")
    view.send(KEY_DOWN, detail=code, state=state)
    view.send(KEY_UP, detail=code, state=state)


def counted(view, desktop, what, **wanted):
    """Waits until the mock's counts are exactly `wanted`."""
    try:
        view.player.wait_for(what, lambda: all(getattr(desktop, k) == v for k, v in wanted.items()))
    except BenchError as error:
        seen = {name: getattr(desktop, name) for name in wanted}
        raise BenchError(f"{error}\nmock counts: {seen}, wanted {wanted}") from None


def unchanged(view, desktop, what, **wanted):
    """Fails if the mock is used again while a late reply could still arrive."""
    counted(view, desktop, what, **wanted)
    view.player.sleep(SETTLE)
    counted(view, desktop, what, **wanted)


def helper_runs(view, count):
    view.player.wait_for(f"account helper run {count}", lambda: view.calls().count("twitch") == count)


def decide(home, answer):
    """Ends the pending sign-in; renamed into place so the helper never reads half a word."""
    part = home / "verdict.part"
    part.write_text(answer)
    part.replace(home / "verdict")


def open_methods(view):
    view.key("a")
    view.expect_status("the service picker", dialog=1)
    view.key("Down")
    view.key("Return")
    view.expect_status("the Twitch sign-in methods", dialog=2)


def request_code(view, desktop, opens):
    """From the methods step, asks for a code and waits for the one launch it causes."""
    view.key("Return")
    view.expect_status("the activation code", dialog=3, phase=7)
    counted(view, desktop, "one browser launch for the new code", opens=opens)


def handoff_case(view, desktop, home):
    view.expect_status("the signed-out start", timeout=6, cards=0, play=0, signed=0, dialog=0)
    open_methods(view)
    unchanged(view, desktop, "the picker to open nothing", opens=0, copies=0)
    if view.calls():
        view.player.fail("a helper ran before a sign-in method was chosen")

    view.key("Down")
    view.key("Return")
    view.expect_status("the absent saved sign-in", timeout=6, dialog=3, phase=5, signed=0)
    unchanged(view, desktop, "the saved sign-in to open nothing", opens=0, copies=0)
    view.key("Return")
    view.expect_status("the way back to the methods", dialog=2)

    (home / "hold-code").touch()
    view.key("Return")
    view.expect_status("the wait for a code", dialog=3)
    helper_runs(view, 2)
    view.key("Escape")
    view.expect_status("Escape to cancel before the code", dialog=0)
    (home / "hold-code").unlink()
    view.hold("a sign-in cancelled before its code replied", SETTLE, dialog=0, signed=0)
    counted(view, desktop, "nothing to open without a code", opens=0, copies=0)

    desktop.held, desktop.succeeds = True, False
    open_methods(view)
    request_code(view, desktop, 1)
    # Cancel, Copy code, Open again: Down from the initial Cancel reaches each in turn.
    view.key("Down")
    view.key("Down")
    view.key("Return")
    unchanged(view, desktop, "no second launch while one is pending", opens=1, copies=0, answered=0)
    desktop.held = False
    counted(view, desktop, "the failed launch to be answered", answered=1)
    view.player.sleep(SETTLE)
    unchanged(view, desktop, "a failed launch not to repeat itself", opens=1, copies=0)

    desktop.succeeds = True
    view.key("Return")
    counted(view, desktop, "Open again to retry the launch", opens=2, answered=2, copies=0)
    view.player.sleep(SETTLE)

    tab(view, SHIFT)
    view.key("Return")
    counted(view, desktop, "Copy code to copy once", opens=2, copies=1)
    view.player.sleep(SETTLE)
    desktop.succeeds = False
    view.key("Return")
    counted(view, desktop, "a second, refused copy", opens=2, copies=2)
    view.hold("copying left the sign-in", SETTLE, dialog=3, phase=7, signed=0)

    decide(home, "approve")
    view.expect_status("the approval to sign in", timeout=6, phase=2, cards=1, signed=1, dialog=0)
    unchanged(view, desktop, "approval to open and copy nothing", opens=2, copies=2)


def cancel_case(view, desktop, home):
    view.expect_status("the signed-out start", timeout=6, cards=0, play=0, signed=0, dialog=0)

    desktop.held = True
    open_methods(view)
    request_code(view, desktop, 1)
    view.key("Escape")
    view.expect_status("Escape to cancel the sign-in", dialog=0, signed=0)
    counted(view, desktop, "Escape to cancel the pending launch", cancelled=1, answered=0)
    decide(home, "approve")
    view.hold("a cancelled sign-in was approved", SETTLE, dialog=0, signed=0)
    (home / "verdict").unlink(missing_ok=True)

    open_methods(view)
    request_code(view, desktop, 2)
    # Three tabs wrap back to Cancel.
    for _ in range(3):
        tab(view)
    view.key("Return")
    view.expect_status("Cancel to return to the methods", dialog=2, signed=0)
    counted(view, desktop, "Cancel to cancel the pending launch", opens=2, cancelled=2, copies=0)

    desktop.held = False
    for opens, answer in ((3, "denied"), (4, "expired")):
        request_code(view, desktop, opens)
        decide(home, answer)
        view.expect_status(f"the {answer} sign-in", timeout=6, dialog=3, phase=5, signed=0)
        runs = view.calls().count("twitch")
        unchanged(view, desktop, f"no launch after {answer}", opens=opens, copies=0)
        if view.calls().count("twitch") != runs:
            view.player.fail(f"the {answer} sign-in was retried by itself")
        view.key("Return")
        view.expect_status("the way back to the methods", dialog=2)

    (home / "signed-in").touch()
    view.key("Down")
    view.key("Return")
    view.expect_status("the saved sign-in", timeout=6, phase=2, cards=1, signed=1, dialog=0)
    view.key("a")
    view.expect_status("the account menu", dialog=4)
    for _ in range(3):
        view.key("Down")
    view.key("Return")
    view.expect_status("sign out to clear the account", timeout=5, phase=6, signed=0, dialog=0)
    unchanged(view, desktop, "the saved sign-in and sign out to open nothing", opens=4, copies=0)


CASES = (("handoff", handoff_case), ("handoff-cancel", cancel_case))


def handoff_smoke(executable: str) -> dict:
    """Runs both cases in the private session; raises BenchError on the first failed check."""
    private_session()
    limit = time.monotonic() + TOTAL_CAP
    cases = {}
    for name, run in CASES:
        started = time.monotonic()
        desktop = MockDesktop()
        with case_home(name) as home:
            tools = replace(mocks(home), twitch=(*PYTHON, ACCOUNT_HELPER, str(home)))
            log = home / "helpers.log"
            with provider_player(executable, spied(tools, log), log, limit,
                                 activate=desktop.activate, mock_copy=desktop.copy) as view:
                run(view, desktop, home)
                if desktop.unexpected:
                    view.player.fail("the browser or clipboard mock was handed something else than the code")
                view.quit()
                if FIXTURE_CODE in view.player.stderr():
                    raise BenchError(f"{name}: the player's messages carry the activation code")
        cleanup = time.monotonic() + 1
        while helpers_alive():
            if time.monotonic() > cleanup:
                raise BenchError(f"{name}: helpers outlived the session")
            time.sleep(0.05)
        cases[name] = {"seconds": round(time.monotonic() - started, 1), "opens": desktop.opens,
                       "copies": desktop.copies, "cancelled": desktop.cancelled}
    return {"arm": "providers", "size": "{}x{}".format(*SIZE), "tools": "mock", "cases": cases}
