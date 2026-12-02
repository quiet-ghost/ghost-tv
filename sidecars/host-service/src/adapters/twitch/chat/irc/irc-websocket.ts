import { z } from "zod";
import type { IrcTimers, IrcTransport } from "./irc-chat-source";

/** Twitch's IRC-over-WebSocket endpoint (TLS). */
export const twitchIrcUrl = "wss://irc-ws.chat.twitch.tv:443";

/** Twitch IRC over Bun's WebSocket; text frames only, each line sent with its CRLF. */
export function createIrcWebSocketTransport(url: string = twitchIrcUrl): IrcTransport {
  return (handlers) => {
    const socket = new WebSocket(url);
    let closed = false;
    const finish = () => {
      if (closed) return;
      closed = true;
      handlers.onClose();
    };
    socket.addEventListener("open", () => {
      if (!closed) handlers.onOpen();
    });
    socket.addEventListener("message", (event) => {
      const frame = z.string().safeParse(event.data);
      if (!closed && frame.success) handlers.onFrame(frame.data);
    });
    socket.addEventListener("close", finish);
    socket.addEventListener("error", () => {
      finish();
      socket.close();
    });
    return {
      send(line) {
        if (!closed && socket.readyState === WebSocket.OPEN) socket.send(`${line}\r\n`);
      },
      close() {
        closed = true;
        socket.close();
      },
    };
  };
}

export const systemIrcTimers: IrcTimers = {
  now: () => Date.now(),
  after(ms, run) {
    const timer = setTimeout(run, ms);
    return () => clearTimeout(timer);
  },
};
