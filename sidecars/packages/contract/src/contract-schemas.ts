import { z } from "zod";
import {
  huntOverlayCardSchema,
  huntOverlayRowSchema,
  huntOverlayViewSchema,
} from "@ghost-stream/domain/overlays/hunt-overlay-view.ts";
import {
  twitchActivitySchema,
  twitchHeldMessageSchema,
  twitchModerationCommandSchema,
  twitchModerationSnapshotSchema,
  twitchSuspiciousMessageSchema,
  twitchUnbanPageSchema,
} from "@ghost-stream/domain/twitch/moderation/twitch-moderation.ts";
import {
  ownerChatChannelSchema,
  ownerChatMonitoredSchema,
} from "@ghost-stream/domain/host/owner-chat.ts";
import { chatChannelSchema } from "@ghost-stream/domain/twitch/chat/chat-workspace.ts";
import {
  chatChatterRoleSchema,
  ownerChatChannelStatusSchema,
  ownerChatModesSchema,
  ownerChatMonitorOrderSchema,
  ownerChatStatusSchema,
  ownerChattersPageSchema,
} from "@ghost-stream/domain/twitch/chat/chat-header.ts";
import {
  chatHistoryPageSchema,
  chatHistoryRecentSchema,
  chatLogPageSchema,
  chatLogStatusSchema,
} from "@ghost-stream/domain/twitch/chat/chat-logs.ts";
import {
  chatLogChannelsSchema,
  chatLogLimitSchema,
  chatLogRetentionSchema,
  chatLoggingSchema,
  chatPreferencesInputSchema,
  chatPreferencesRecordSchema,
  chatPreferencesSchema,
} from "@ghost-stream/domain/twitch/chat/chat-preferences.ts";
import {
  twitchChatMessageSchema,
  twitchChatModerationSchema,
  twitchChatNoticeSchema,
  twitchChatSnapshotSchema,
  twitchChatStateSchema,
  twitchMessagePartSchema,
} from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import { twitchChatFrameSchema } from "@ghost-stream/domain/twitch/chat/twitch-chat-frame.ts";
import { twitchBadgeCatalogueSchema } from "@ghost-stream/domain/twitch/chat/twitch-chat-badges.ts";
import { chatEmoteProviderStatusSchema } from "@ghost-stream/domain/twitch/chat/chat-emotes.ts";
import {
  ownerChatEmoteImagesSchema,
  ownerChatEmoteProviderSchema,
  ownerChatEmoteSchema,
  ownerChatEmoteScopeSchema,
  ownerChatEmoteSetSchema,
} from "@ghost-stream/domain/twitch/chat/owner-chat-emotes.ts";
import {
  twitchSubGifterSchema,
  twitchSubTierSchema,
  twitchUserBanSchema,
  twitchUserCardReasonSchema,
  twitchUserCardSchema,
  twitchUserFollowSchema,
  twitchUserProfileSchema,
  twitchUserRolePartSchema,
  twitchUserSubscriptionSchema,
} from "@ghost-stream/domain/twitch/chat/twitch-user-card.ts";
import {
  twitchSendInputSchema,
  twitchSendResultSchema,
} from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { twitchOverviewSchema } from "@ghost-stream/domain/twitch/overview/twitch-overview.ts";
import {
  twitchStreamAdScheduleSchema,
  twitchStreamBroadcastSchema,
  twitchStreamCategoriesSchema,
  twitchStreamCategorySchema,
  twitchStreamCommandSchema,
  twitchStreamInfoSchema,
  twitchStreamLabelSchema,
  twitchStreamPollSchema,
  twitchStreamPredictionSchema,
  twitchStreamReceiptSchema,
  twitchStreamSnapshotSchema,
  twitchStreamSubscribersSchema,
} from "@ghost-stream/domain/twitch/stream/twitch-stream.ts";
import {
  twitchStreamActivityKindSchema,
  twitchStreamActivitySchema,
} from "@ghost-stream/domain/twitch/stream/twitch-stream-activity.ts";
import {
  twitchStreamGoalSchema,
  twitchStreamGoalTypeSchema,
} from "@ghost-stream/domain/twitch/stream/twitch-stream-goals.ts";
import { twitchStreamSessionSchema } from "@ghost-stream/domain/twitch/stream/twitch-stream-session.ts";
import {
  twitchRedemptionSchema,
  twitchRewardCommandSchema,
  twitchRewardQueueSchema,
  twitchRewardReceiptSchema,
  twitchRewardSchema,
  twitchRewardsSchema,
} from "@ghost-stream/domain/twitch/stream/twitch-stream-rewards.ts";
import {
  twitchWhisperConversationSchema,
  twitchWhisperDirectionSchema,
  twitchWhisperInboxSchema,
  twitchWhisperMessageSchema,
  twitchWhisperReceivingSchema,
  twitchWhisperRecipientSchema,
  twitchWhisperSendSchema,
  twitchWhisperSummarySchema,
  twitchWhisperUserSchema,
} from "@ghost-stream/domain/twitch/whispers/twitch-whispers.ts";
import { importSummarySchema } from "@ghost-stream/domain/ledger/bet-import.ts";
import { assignedImportSchema } from "@ghost-stream/domain/ledger/profile-report.ts";
import {
  walletImportHistorySchema,
  walletKindSchema,
  walletSettingsSchema,
  walletSummarySchema,
} from "@ghost-stream/domain/wallet/wallet-ledger.ts";
import {
  walletMovementViewSchema,
  walletTotalsViewSchema,
  walletViewSchema,
} from "@ghost-stream/domain/wallet/wallet-view.ts";
import { ledgerProfileIdSchema } from "@ghost-stream/domain/ledger-profile.ts";
import { workspaceSchema } from "@ghost-stream/domain/ledger/ledger-store.ts";
import {
  ledgerChartAxisSchema,
  ledgerCurrencyTotalsViewSchema,
  ledgerFormGamesSchema,
  ledgerGameExportSchema,
  ledgerGameTimelineViewSchema,
  ledgerHistoryViewSchema,
  ledgerReportViewSchema,
  ledgerTimelineCheckpointSchema,
  ledgerToneSchema,
} from "@ghost-stream/domain/ledger/ledger-view.ts";
import { hostMemberSchema } from "@ghost-stream/domain/host/host-members.ts";
import { hostInviteSchema } from "@ghost-stream/domain/host/host-pairing.ts";
import {
  hostJoinStatusSchema,
  hostWorkspaceSchema,
} from "@ghost-stream/domain/host/host-workspaces.ts";
import {
  huntOverlayExpectedSchema,
  huntOverlayManagementSchema,
} from "@ghost-stream/domain/overlays/hunt-overlay-store.ts";
import { HuntOverlaySettings } from "@ghost-stream/domain/overlays/hunt-overlay-settings.ts";
import { currencySchema } from "@ghost-stream/domain/bet-money.ts";
import {
  hostEventChangeSchema,
  hostEventClosedSchema,
  hostEventSnapshotSchema,
  hostEventValueSchemas,
} from "@ghost-stream/domain/host/host-events.ts";
import {
  hostRemoteStatusSchema,
  hostTunnelStateSchema,
} from "@ghost-stream/domain/host/host-remote.ts";
import {
  hostSignInOwnerSchema,
  hostSignInStatusSchema,
  hostSignOutSchema,
} from "@ghost-stream/domain/host/host-sign-in.ts";
import {
  homeActivityFilterSchema,
  homeColumnSchema,
  homeLayoutSchema,
  homeLayoutsSchema,
  homePanelIdSchema,
  homePanelSchema,
  homeQuickActionSchema,
  hostPreferencesSchema,
  hostPreferencesUpdateSchema,
  optionalToolSchema,
} from "@ghost-stream/domain/host/host-preferences.ts";
import { serviceRegistrationSchema } from "@ghost-stream/domain/host/service-registration.ts";
import { toolGrantSchema } from "@ghost-stream/domain/host/tool-grants.ts";
import {
  bonusBadgeSchema,
  bonusGameSchema,
  bonusHuntMutationSchema,
  bonusHuntPageSchema,
  bonusHuntSchema,
} from "@ghost-stream/domain/hunts/bonus-hunt.ts";
import {
  bonusHuntHighlightSchema,
  bonusHuntViewSchema,
} from "@ghost-stream/domain/hunts/bonus-hunt-view.ts";
import {
  bonusHuntHistoryItemSchema,
  bonusHuntHistoryViewSchema,
} from "@ghost-stream/domain/hunts/bonus-hunt-history-view.ts";
import { bonusHuntPreviewSchema } from "@ghost-stream/domain/hunts/bonus-hunt-preview.ts";
import {
  gameCatalogSearchSchema,
  playedGamesSchema,
} from "@ghost-stream/domain/catalog/game-catalog.ts";
import {
  gamePickerCatalogSchema,
  gamePickerEntrySchema,
  gamePickerSelectionSchema,
  gamePickerSpinSchema,
} from "@ghost-stream/domain/catalog/game-picker.ts";
import {
  antePriceCellSchema,
  antePriceViewSchema,
} from "@ghost-stream/domain/ante-prices/ante-price-view.ts";
import { ledgerFailureSchema } from "@ghost-stream/domain/ledger-result.ts";
import {
  obsConnectionInputSchema,
  obsConnectionSettingsSchema,
  obsPasswordInputSchema,
} from "@ghost-stream/domain/obs/obs-connection.ts";
import {
  obsFramesViewSchema,
  obsHealthSchema,
  obsStreamViewSchema,
} from "@ghost-stream/domain/obs/obs-health.ts";
import {
  obsCommandSchema,
  obsConnectionStateSchema,
  obsStatusViewSchema,
  obsTestResultSchema,
} from "@ghost-stream/domain/obs/obs-monitor.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import {
  gameCallDrawInputSchema,
  gameCallGameSchema,
  gameCallMutationSchema,
  gameCallReceiptSchema,
  gameCallSnapshotSchema,
} from "@ghost-stream/domain/twitch/calls/game-call-pool.ts";
import {
  giveawayInputSchema,
  giveawayReceiptSchema,
  giveawaySnapshotSchema,
} from "@ghost-stream/domain/twitch/giveaways/giveaway.ts";

/**
 * The HTTP/SSE contract the Rune client reads and writes (specs/standalone-host.md, Client/service contract). Each
 * entry becomes a named JSON Schema definition and a Rust type in `crates/stream-contract`. Shared schemas are listed too, so
 * every use refers to one type instead of a copy per field.
 */
export const contractSchemas = {
  // Shared building blocks.
  Currency: currencySchema,
  TwitchUserId: twitchUserIdSchema,
  ToolGrant: toolGrantSchema,
  LedgerFailure: ledgerFailureSchema,
  BonusHunt: bonusHuntSchema,
  GiveawaySnapshot: giveawaySnapshotSchema,
  GameCallSnapshot: gameCallSnapshotSchema,
  // Service discovery and errors.
  ServiceRegistration: serviceRegistrationSchema,
  FailureBody: z.object({ error: ledgerFailureSchema }),
  // Owner sign-in and hosting.
  HostSignInOwner: hostSignInOwnerSchema,
  HostSignInStatus: hostSignInStatusSchema,
  HostSignOut: hostSignOutSchema,
  HostTunnelState: hostTunnelStateSchema,
  HostRemoteStatus: hostRemoteStatusSchema,
  HostRemoteStart: z.object({ acceptNotice: z.boolean() }),
  // Install preferences (`/api/host/preferences`, owner only).
  OptionalTool: optionalToolSchema,
  HomePanelId: homePanelIdSchema,
  HomeColumn: homeColumnSchema,
  HomeActivityFilter: homeActivityFilterSchema,
  HomePanel: homePanelSchema,
  HomeLayout: homeLayoutSchema,
  HomeLayouts: homeLayoutsSchema,
  HomeQuickAction: homeQuickActionSchema,
  HostPreferences: hostPreferencesSchema,
  HostPreferencesUpdate: hostPreferencesUpdateSchema,
  // Giveaways (`/api/giveaways/:channelId`).
  GiveawayInput: giveawayInputSchema,
  GiveawayReceipt: giveawayReceiptSchema,
  // Game calls (`/api/calls/:channelId`).
  GameCallGame: gameCallGameSchema,
  GameCallMutation: gameCallMutationSchema,
  GameCallMutationResult: z.object({ revision: z.number().int().nonnegative() }),
  GameCallDrawInput: gameCallDrawInputSchema,
  GameCallReceipt: gameCallReceiptSchema,
  GameCallSearch: z.object({ games: z.array(gameCallGameSchema) }),
  GameCallCatalogRefresh: z.object({ count: z.number().int().nonnegative() }),
  // Bonus hunts (`/api/hunts`).
  BonusGame: bonusGameSchema,
  BonusBadge: bonusBadgeSchema,
  BonusHuntHighlight: bonusHuntHighlightSchema,
  BonusHuntView: bonusHuntViewSchema,
  BonusHuntHistoryItem: bonusHuntHistoryItemSchema,
  BonusHuntHistoryView: bonusHuntHistoryViewSchema,
  BonusHuntPreview: bonusHuntPreviewSchema,
  BonusHuntPage: bonusHuntPageSchema,
  BonusHuntMutation: bonusHuntMutationSchema,
  GameCatalogSearch: gameCatalogSearchSchema,
  PlayedGames: playedGamesSchema,
  // Game picker (`/api/game-picker`, `/api/game-picker/spin`; refreshing answers a `GameCallCatalogRefresh`).
  GamePickerEntry: gamePickerEntrySchema,
  GamePickerSelection: gamePickerSelectionSchema,
  GamePickerCatalog: gamePickerCatalogSchema,
  GamePickerSpin: gamePickerSpinSchema,
  // Ante prices (`/api/ante-prices/view`).
  AntePriceCell: antePriceCellSchema,
  AntePriceView: antePriceViewSchema,
  // Stream widgets (`/api/hunt-overlay`).
  HuntOverlaySettings: HuntOverlaySettings.schema,
  HuntOverlayExpected: huntOverlayExpectedSchema,
  HuntOverlayManagement: huntOverlayManagementSchema,
  HuntOverlayLink: z.object({ url: z.url() }),
  HuntOverlayCard: huntOverlayCardSchema,
  HuntOverlayRow: huntOverlayRowSchema,
  HuntOverlayView: huntOverlayViewSchema,
  // Paired members and invites (`/api/members`).
  HostMember: hostMemberSchema,
  HostMembers: z.array(hostMemberSchema),
  HostInvite: hostInviteSchema,
  HostInvites: z.array(hostInviteSchema),
  /** The only response that contains an invite's code. */
  HostInviteCreated: hostInviteSchema.extend({ code: z.string(), url: z.url().nullable() }),
  // Workspaces this device joined (`/api/workspaces`, owner listener only).
  HostWorkspace: hostWorkspaceSchema,
  HostWorkspaces: z.array(hostWorkspaceSchema),
  HostJoinStatus: hostJoinStatusSchema,
  WorkspaceSession: z.object({
    origin: z.url(),
    session: z.string(),
    workspace: hostWorkspaceSchema,
  }),
  // Reports and history (`/api/report/view`, `/api/history/view`, `/api/game-timeline/view`, `/api/currencies/view`).
  LedgerWorkspace: workspaceSchema,
  LedgerTone: ledgerToneSchema,
  LedgerFormGames: ledgerFormGamesSchema,
  LedgerChartAxis: ledgerChartAxisSchema,
  LedgerReportView: ledgerReportViewSchema,
  LedgerHistoryView: ledgerHistoryViewSchema,
  LedgerTimelineCheckpoint: ledgerTimelineCheckpointSchema,
  LedgerGameTimelineView: ledgerGameTimelineViewSchema,
  LedgerCurrencyTotalsView: ledgerCurrencyTotalsViewSchema,
  LedgerGameExport: ledgerGameExportSchema,
  // CSV imports (`/api/imports`, `/api/imports/preview`, `/api/wallet/preview`, `/api/wallet/imports`).
  ImportSummary: importSummarySchema,
  AssignedImport: assignedImportSchema,
  WalletKind: walletKindSchema,
  WalletSummary: walletSummarySchema,
  WalletImportReceipt: z.object({
    profileId: ledgerProfileIdSchema,
    kind: walletKindSchema,
    summary: walletSummarySchema,
  }),
  WalletImportHistory: walletImportHistorySchema,
  // Wallet and account settings (`/api/wallet/view`, `PUT /api/wallet/settings`).
  WalletSettings: walletSettingsSchema,
  WalletTotalsView: walletTotalsViewSchema,
  WalletMovementView: walletMovementViewSchema,
  WalletView: walletViewSchema,
  // Stream status (`/api/overview/:channelId`, on this device's own service).
  TwitchOverview: twitchOverviewSchema,
  // The owner's stream manager (`/api/stream`, `/api/stream/categories`, `POST /api/stream/actions`; own service).
  TwitchStreamLabel: twitchStreamLabelSchema,
  TwitchStreamCategory: twitchStreamCategorySchema,
  TwitchStreamCategories: twitchStreamCategoriesSchema,
  TwitchStreamInfo: twitchStreamInfoSchema,
  TwitchStreamBroadcast: twitchStreamBroadcastSchema,
  TwitchStreamSubscribers: twitchStreamSubscribersSchema,
  TwitchStreamPoll: twitchStreamPollSchema,
  TwitchStreamPrediction: twitchStreamPredictionSchema,
  TwitchStreamAdSchedule: twitchStreamAdScheduleSchema,
  TwitchStreamActivityKind: twitchStreamActivityKindSchema,
  TwitchStreamActivity: twitchStreamActivitySchema,
  TwitchStreamGoalType: twitchStreamGoalTypeSchema,
  TwitchStreamGoal: twitchStreamGoalSchema,
  TwitchStreamSession: twitchStreamSessionSchema,
  TwitchStreamSnapshot: twitchStreamSnapshotSchema,
  TwitchStreamCommand: twitchStreamCommandSchema,
  TwitchStreamReceipt: twitchStreamReceiptSchema,
  // Channel point rewards (`/api/stream/rewards`, `/queue`, `POST /actions`; the queue is also in each snapshot).
  TwitchRedemption: twitchRedemptionSchema,
  TwitchRewardQueue: twitchRewardQueueSchema,
  TwitchReward: twitchRewardSchema,
  TwitchRewards: twitchRewardsSchema,
  TwitchRewardCommand: twitchRewardCommandSchema,
  TwitchRewardReceipt: twitchRewardReceiptSchema,
  // The owner's whispers (`/api/whispers`, `/api/whispers/:userId`, `/events` SSE; own service).
  TwitchWhisperUser: twitchWhisperUserSchema,
  TwitchWhisperDirection: twitchWhisperDirectionSchema,
  TwitchWhisperMessage: twitchWhisperMessageSchema,
  TwitchWhisperSummary: twitchWhisperSummarySchema,
  TwitchWhisperConversation: twitchWhisperConversationSchema,
  TwitchWhisperReceiving: twitchWhisperReceivingSchema,
  TwitchWhisperInbox: twitchWhisperInboxSchema,
  TwitchWhisperRecipient: twitchWhisperRecipientSchema,
  TwitchWhisperSend: twitchWhisperSendSchema,
  // Chat on this device's own service (`/api/chat`).
  OwnerChatChannel: ownerChatChannelSchema,
  OwnerChatChannels: z.array(ownerChatChannelSchema),
  TwitchMessagePart: twitchMessagePartSchema,
  TwitchChatMessage: twitchChatMessageSchema,
  TwitchChatNotice: twitchChatNoticeSchema,
  TwitchChatModeration: twitchChatModerationSchema,
  TwitchChatState: twitchChatStateSchema,
  TwitchChatSnapshot: twitchChatSnapshotSchema,
  TwitchChatFrame: twitchChatFrameSchema,
  TwitchSendInput: twitchSendInputSchema,
  TwitchSendResult: twitchSendResultSchema,
  // Channels the owner added (`/api/chat/monitored`).
  ChatChannel: chatChannelSchema,
  OwnerChatMonitored: ownerChatMonitoredSchema,
  // The chat header (`/api/chat/status`, `/modes/:channelId`, `/chatters/:channelId`, `PUT /monitored/order`).
  OwnerChatChannelStatus: ownerChatChannelStatusSchema,
  OwnerChatStatus: ownerChatStatusSchema,
  OwnerChatModes: ownerChatModesSchema,
  ChatChatterRole: chatChatterRoleSchema,
  OwnerChattersPage: ownerChattersPageSchema,
  OwnerChatMonitorOrder: ownerChatMonitorOrderSchema,
  // Saved chat logs on this computer (`/api/chat/logs`).
  ChatLogRetention: chatLogRetentionSchema,
  ChatLogLimit: chatLogLimitSchema,
  ChatLogChannels: chatLogChannelsSchema,
  ChatLogging: chatLoggingSchema,
  ChatLogStatus: chatLogStatusSchema,
  ChatLogPage: chatLogPageSchema,
  // A channel's earlier messages (`/api/chat/history/:channelId`).
  ChatHistoryRecent: chatHistoryRecentSchema,
  ChatHistoryPage: chatHistoryPageSchema,
  // The owner's chat customization: display, highlights and ignores (`/api/chat/preferences`).
  ChatPreferences: chatPreferencesSchema,
  ChatPreferencesRecord: chatPreferencesRecordSchema,
  ChatPreferencesInput: chatPreferencesInputSchema,
  // Badge art (`/api/chat/badges/:channelId`).
  TwitchBadgeCatalogue: twitchBadgeCatalogueSchema,
  // The user card (`/api/chat/users/:channelId/:userId/card`).
  TwitchUserCard: twitchUserCardSchema,
  TwitchUserCardReason: twitchUserCardReasonSchema,
  TwitchUserProfile: twitchUserProfileSchema,
  TwitchUserFollow: twitchUserFollowSchema,
  TwitchUserSubscription: twitchUserSubscriptionSchema,
  TwitchSubTier: twitchSubTierSchema,
  TwitchSubGifter: twitchSubGifterSchema,
  TwitchUserRolePart: twitchUserRolePartSchema,
  TwitchUserBan: twitchUserBanSchema,
  // Emotes for the owner's chat (`/api/chat/emotes/:channelId`): 7TV, BTTV, FFZ and their own Twitch emotes.
  OwnerChatEmoteProvider: ownerChatEmoteProviderSchema,
  OwnerChatEmoteScope: ownerChatEmoteScopeSchema,
  OwnerChatEmoteImages: ownerChatEmoteImagesSchema,
  OwnerChatEmote: ownerChatEmoteSchema,
  ChatEmoteProviderStatus: chatEmoteProviderStatusSchema,
  OwnerChatEmoteSet: ownerChatEmoteSetSchema,
  // Moderation on this device's own service (`/api/moderation/:channelId`).
  TwitchHeldMessage: twitchHeldMessageSchema,
  TwitchSuspiciousMessage: twitchSuspiciousMessageSchema,
  TwitchActivity: twitchActivitySchema,
  TwitchModerationSnapshot: twitchModerationSnapshotSchema,
  TwitchModerationCommand: twitchModerationCommandSchema,
  TwitchUnbanPage: twitchUnbanPageSchema,
  // This device's OBS (`/api/obs`, owner listener only).
  ObsConnectionSettings: obsConnectionSettingsSchema,
  ObsPasswordInput: obsPasswordInputSchema,
  ObsConnectionInput: obsConnectionInputSchema,
  ObsTestResult: obsTestResultSchema,
  ObsConnectionState: obsConnectionStateSchema,
  ObsHealth: obsHealthSchema,
  ObsFramesView: obsFramesViewSchema,
  ObsStreamView: obsStreamViewSchema,
  ObsStatusView: obsStatusViewSchema,
  ObsCommand: obsCommandSchema,
  // Event stream (`GET /api/events`); each domain's value is one type in snapshots and changes alike.
  GrantsValue: hostEventValueSchemas.grants,
  HuntValue: hostEventValueSchemas.hunt,
  WidgetTargetValue: hostEventValueSchemas["widget-target"],
  GiveawaysValue: hostEventValueSchemas.giveaways,
  CallsValue: hostEventValueSchemas.calls,
  HostEventSnapshot: hostEventSnapshotSchema,
  HostEventChange: hostEventChangeSchema,
  HostEventClosed: hostEventClosedSchema,
} as const satisfies Record<string, z.ZodType>;
