import { createHostSignIn, hostOwnerScopes } from "@ghost-stream/domain/host/host-sign-in.ts";
import type { HostSignIn } from "@ghost-stream/domain/host/host-sign-in.ts";
import type { HostOwnerStore } from "@ghost-stream/domain/host/host-owner.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { createOsKeychain, loadOrCreateTokenKey } from "../adapters/secrets/os-keychain";
import type { OsKeychain } from "../adapters/secrets/os-keychain";
import { createTwitchDeviceCodeSource } from "../adapters/twitch/auth/twitch-device-code";
import { createTwitchIdentitySource } from "../adapters/twitch/auth/twitch-identity";
import { createTwitchTokenVault } from "../adapters/twitch/auth/twitch-token-vault";
import { createWorkspaceJoin } from "@ghost-stream/domain/host/host-workspaces.ts";
import type {
  HostWorkspaceStore,
  WorkspaceJoin,
} from "@ghost-stream/domain/host/host-workspaces.ts";
import { createSecretBox } from "../adapters/host/secret-box";
import { createTwitchOverviewSource } from "../adapters/twitch/overview/twitch-overview";
import { createOwnerOverview } from "@ghost-stream/domain/twitch/overview/twitch-overview.ts";
import type { OwnerOverview } from "@ghost-stream/domain/twitch/overview/twitch-overview.ts";
import { createRemoteHost } from "../adapters/host/remote-host";
import { createHostOwnerToken } from "@ghost-stream/domain/host/host-owner-token.ts";
import type { HostOwnerToken } from "@ghost-stream/domain/host/host-owner-token.ts";
import { createHostChannelRoles } from "@ghost-stream/domain/host/host-channel-roles.ts";
import type { HostChannelRoles } from "@ghost-stream/domain/host/host-channel-roles.ts";
import { createTwitchModerationSource } from "../adapters/twitch/moderation/twitch-moderation";
import { createTwitchStreamSource } from "../adapters/twitch/stream/twitch-stream";
import { createOwnerStream } from "@ghost-stream/domain/twitch/stream/twitch-stream.ts";
import type { OwnerStream } from "@ghost-stream/domain/twitch/stream/twitch-stream.ts";
import { createOwnerStreamLive } from "@ghost-stream/domain/twitch/stream/twitch-stream-live.ts";
import type { OwnerStreamLive } from "@ghost-stream/domain/twitch/stream/twitch-stream-live.ts";
import { createTwitchStreamEvents } from "../adapters/twitch/stream/twitch-stream-events";
import { createTwitchRewardsSource } from "../adapters/twitch/stream/twitch-rewards";
import { createOwnerRewards } from "@ghost-stream/domain/twitch/stream/twitch-stream-rewards.ts";
import { EventSubSessions } from "../adapters/twitch/eventsub/eventsub-session";
import { createOwnerEventSub } from "./owner-eventsub";
import { createOwnerWhispers } from "@ghost-stream/domain/twitch/whispers/twitch-whispers.ts";
import type { OwnerWhispers } from "@ghost-stream/domain/twitch/whispers/twitch-whispers.ts";
import { createTwitchWhisperEvents } from "../adapters/twitch/whispers/twitch-whisper-events";
import { createTwitchWhisperSource } from "../adapters/twitch/whispers/twitch-whispers";
import type { OwnerEventSub } from "./owner-eventsub";

/** Keychain service name for the token encryption key. */
export const keychainService = "ghost-stream";

/**
 * The owner's Device Code sign-in with a public Twitch client. Fails at startup when the OS keyring is unavailable,
 * rather than storing tokens unprotected.
 */
export async function createOwnerSignIn(input: {
  readonly clientId: string;
  readonly hostOwner: HostOwnerStore;
  readonly hostWorkspaces: HostWorkspaceStore;
  readonly now: () => Date;
  readonly fetcher?: (request: Request) => Promise<Response>;
  readonly keychain?: OsKeychain;
}): Promise<
  LedgerResult<{
    /** Sign-in and sign-out; the composer stops the owner's Twitch work through `onSignedOut`. */
    readonly signIn: HostSignIn;
    /** The owner's grant as a refreshed, validated account for Twitch calls. */
    readonly token: HostOwnerToken;
    /** Members' real moderator role in the owner's channel. */
    readonly roles: HostChannelRoles;
    /** Joining other installs: identity proof with this client, sessions sealed under the keyring key. */
    readonly join: WorkspaceJoin;
    /** Any channel's stream status, read with the owner's own token. */
    readonly overview: OwnerOverview;
    /** The owner's Stream Manager on their own channel, with their own token. */
    readonly stream: OwnerStream;
    /** The same Stream Manager kept current over the owner's shared EventSub session while a window watches it. */
    readonly streamLive: OwnerStreamLive;
    /** The owner's whispers, received on the shared EventSub session and kept in memory. */
    readonly whispers: OwnerWhispers;
    readonly eventSub: OwnerEventSub;
  }>
> {
  const fetcher = input.fetcher ?? fetch;
  const key = await loadOrCreateTokenKey(input.keychain ?? createOsKeychain(keychainService));
  if (!key.ok) return key;
  const vault = await createTwitchTokenVault(key.value, input.clientId);
  if (!vault.ok) return vault;
  const identity = createTwitchIdentitySource(fetcher, input.clientId);
  const deviceCode = createTwitchDeviceCodeSource(fetcher, input.clientId);
  const validate = (accessToken: string) => identity.validate(accessToken);
  const clock = () => input.now().getTime();
  const token = createHostOwnerToken({
    store: input.hostOwner,
    vault: vault.value,
    source: deviceCode,
    validate,
    now: clock,
  });
  const moderation = createTwitchModerationSource(fetcher, input.clientId, clock);
  const box = await createSecretBox(key.value);
  if (!box.ok) return box;
  const streamSource = createTwitchStreamSource(fetcher, input.clientId, clock);
  const eventSub = createOwnerEventSub(input.clientId, fetcher);
  const stream = createOwnerStream({
    source: streamSource,
    account: () => token.account(),
    now: clock,
    rewards: createOwnerRewards({
      source: createTwitchRewardsSource(fetcher, input.clientId, clock),
      account: () => token.account(),
    }),
  });
  return LedgerResult.ok({
    signIn: createHostSignIn({
      scopes: hostOwnerScopes,
      now: input.now,
      source: deviceCode,
      validate,
      vault: vault.value,
      store: input.hostOwner,
      async accessToken() {
        const account = await token.account();
        return account.ok ? LedgerResult.ok(account.value.tokens.accessToken) : account;
      },
      revoke: (accessToken) => identity.revoke(accessToken),
    }),
    token,
    eventSub,
    overview: createOwnerOverview({
      source: createTwitchOverviewSource(fetcher, input.clientId, clock),
      account: () => token.account(),
      now: clock,
    }),
    stream,
    streamLive: createOwnerStreamLive({
      stream,
      source: streamSource,
      events: createTwitchStreamEvents(EventSubSessions.shared(eventSub.session)),
      account: (force) => token.account(force),
      now: clock,
    }),
    whispers: createOwnerWhispers({
      account: (force) => token.account(force),
      events: createTwitchWhisperEvents(EventSubSessions.shared(eventSub.session)),
      source: createTwitchWhisperSource(fetcher, input.clientId),
      now: clock,
      id: () => crypto.randomUUID(),
    }),
    join: createWorkspaceJoin({
      source: deviceCode,
      revoke: (accessToken) => identity.revoke(accessToken),
      remote: createRemoteHost(fetcher),
      store: input.hostWorkspaces,
      box: box.value,
      now: input.now,
      id: () => crypto.randomUUID(),
    }),
    roles: createHostChannelRoles({
      owner: token,
      moderatorOf: (broadcaster, userId) => moderation.moderatorOf(broadcaster, userId),
      now: clock,
    }),
  });
}
