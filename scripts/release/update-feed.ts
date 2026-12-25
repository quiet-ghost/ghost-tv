/**
 * The update feed the update checks serve on loopback, signed with their throwaway key and laid out
 * as published: for a stable version `stable.json`, for a development one the pointer `latest` and
 * `dev-<N>/dev.json`. A check changes parts of the offer to make each refusal.
 */
import { createHash } from "node:crypto";
import { createReadStream, readFileSync } from "node:fs";
import { createServer } from "node:http";
import { Schema } from "effect";
import { parseDevVersion } from "../dev-channel/version.ts";
import { type TestKey, signFile } from "../windows/minisign.ts";

/** A file the feed can offer. */
export interface Artifact {
  readonly path: string;
  readonly size: number;
  readonly sha256: string;
}

export function artifact(path: string): Artifact {
  const bytes = readFileSync(path);
  return { path, size: bytes.length, sha256: createHash("sha256").update(bytes).digest("hex") };
}

export interface Offer {
  /** The version the signed feed names. */
  readonly version: string;
  readonly channel: "stable" | "dev";
  readonly signer: TestKey;
  /** The build a development channel's pointer names. */
  readonly pointer: number;
  readonly file: Artifact;
  /** What the signed feed says the file's SHA-256 is. */
  readonly sha256: string;
  /** The download is cut off halfway. */
  readonly truncated: boolean;
}

export interface UpdateFeed {
  /** What GHOST_TV_UPDATE_FEED is set to. */
  readonly address: string;
  /** Every path asked for, in order. */
  readonly requests: string[];
  /** Where the offered file and its feed's signature are asked for. */
  readonly filePath: string;
  signaturePath(): string;
  /** Offers `file` honestly, as the version the feed was started for, but for `changes`. */
  serve(file: Artifact, changes?: Partial<Offer>): void;
  /** Stops listening, as if the network were gone; `listen` brings it back at the same address. */
  stop(): Promise<void>;
  listen(): Promise<void>;
}

export interface FeedOptions {
  /** The version on offer. */
  readonly version: string;
  readonly key: TestKey;
  readonly target: "linux-x86_64" | "windows-x86_64";
  readonly file: Artifact;
  /** 0 picks a free port. */
  readonly port?: number;
  /** Told each path as it's asked for. */
  readonly onRequest?: (path: string) => void;
}

export async function startFeed(options: FeedOptions): Promise<UpdateFeed> {
  const dev = parseDevVersion(options.version);
  const honest = { version: options.version, channel: dev ? "dev" : "stable", signer: options.key, pointer: dev?.number ?? 0, truncated: false } as const;
  const filePath = "/update";
  const requests: string[] = [];
  let offer: Offer = { ...honest, file: options.file, sha256: options.file.sha256 };
  let port = options.port ?? 0;
  const feedPath = (): string => (dev ? `/dev-${offer.pointer}/dev.json` : "/stable.json");
  const server = createServer((req, res) => {
    const url = req.url ?? "";
    requests.push(url);
    options.onRequest?.(url);
    if (dev && url === "/latest") {
      res.writeHead(200).end(`${offer.pointer}\n`);
    } else if (url === feedPath() || url === `${feedPath()}.minisig`) {
      const feed = Buffer.from(JSON.stringify({
        schema: 1, app: "ghost-tv", channel: offer.channel, version: offer.version,
        targets: { [options.target]: { url: `http://127.0.0.1:${port}${filePath}`, size: offer.file.size, sha256: offer.sha256, rollout_percent: 100, required: false } },
      }));
      res.writeHead(200).end(url === feedPath() ? feed : signFile(offer.signer, feed));
    } else if (url === filePath) {
      res.writeHead(200, { "content-length": offer.file.size });
      if (offer.truncated) {
        const half = createReadStream(offer.file.path, { end: Math.floor(offer.file.size / 2) });
        half.on("end", () => res.destroy()).pipe(res, { end: false });
      } else {
        createReadStream(offer.file.path).pipe(res);
      }
    } else {
      res.writeHead(404).end();
    }
  });
  const listen = async (): Promise<void> => {
    await new Promise<void>((done, failed) => {
      server.once("error", failed);
      server.listen(port, "127.0.0.1", () => {
        server.off("error", failed);
        done();
      });
    });
    port = Schema.decodeUnknownSync(Schema.Struct({ port: Schema.Number }))(server.address()).port;
  };
  await listen();
  const base = `http://127.0.0.1:${port}`;
  return {
    address: dev ? base : `${base}/stable.json`,
    requests,
    filePath,
    signaturePath: () => `${feedPath()}.minisig`,
    serve: (file, changes = {}) => {
      offer = { ...honest, file, sha256: file.sha256, ...changes };
    },
    stop: async () => {
      server.closeAllConnections();
      await new Promise<void>((done) => server.close(() => done()));
    },
    listen,
  };
}
