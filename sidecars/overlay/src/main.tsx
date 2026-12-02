import * as React from "react";
import { createRoot } from "react-dom/client";
import { huntOverlaySecretSchema } from "@ghost-stream/domain/overlays/hunt-overlay-credentials.ts";
import { createHuntOverlayPoller, readHuntOverlayState } from "./hunt-overlay-client";
import type { HuntOverlayConnection } from "./hunt-overlay-client";
import { HuntOverlayView } from "./hunt-overlay";

function OverlaySource() {
  const [token, setToken] = React.useState(() => window.location.hash.slice(1));
  const [received, setReceived] = React.useState<{
    token: string;
    connection: HuntOverlayConnection;
  }>({ token, connection: { kind: "loading" } });
  const parsed = huntOverlaySecretSchema.safeParse(token);
  const validToken = parsed.success ? parsed.data : null;
  React.useEffect(() => {
    const changed = () => setToken(window.location.hash.slice(1));
    window.addEventListener("hashchange", changed);
    return () => window.removeEventListener("hashchange", changed);
  }, []);
  React.useEffect(() => {
    if (validToken === null) return;
    const poller = createHuntOverlayPoller(
      validToken,
      {
        read: readHuntOverlayState,
        now: Date.now,
        schedule(callback, delay) {
          const timer = window.setTimeout(callback, delay);
          return () => window.clearTimeout(timer);
        },
      },
      (connection) => setReceived({ token: validToken, connection }),
    );
    const resume = () => {
      if (document.visibilityState === "visible") poller.refresh();
    };
    document.addEventListener("visibilitychange", resume);
    window.addEventListener("online", resume);
    return () => {
      poller.stop();
      document.removeEventListener("visibilitychange", resume);
      window.removeEventListener("online", resume);
    };
  }, [validToken]);
  const connection: HuntOverlayConnection =
    validToken === null
      ? { kind: "invalid" }
      : received.token === validToken
        ? received.connection
        : { kind: "loading" };
  const last = connection.kind === "live" || connection.kind === "stale" ? connection.last : null;
  return (
    <>
      {last && <HuntOverlayView state={last.state} />}
      {connection.kind === "invalid" && (
        <output className="obs-connection">
          Overlay link unavailable. Copy the current link from Widgets.
        </output>
      )}
      {connection.kind === "loading" && (
        <output className="obs-connection">Connecting to your hunt…</output>
      )}
      {connection.kind === "stale" && (
        <output className="obs-connection">
          Reconnecting
          {last
            ? ` · Last update ${new Date(last.receivedAt).toLocaleTimeString()}`
            : " · Waiting for hunt data"}
        </output>
      )}
    </>
  );
}

const root = document.getElementById("root");
if (!root) throw new Error("Overlay root element is missing.");
createRoot(root).render(
  <React.StrictMode>
    <OverlaySource />
  </React.StrictMode>,
);
