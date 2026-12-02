CREATE TABLE `bonus_hunts` (
	`owner_id` text NOT NULL,
	`id` text NOT NULL,
	`status` text NOT NULL,
	`created_at` text NOT NULL,
	`revision` integer NOT NULL,
	`payload` text NOT NULL,
	PRIMARY KEY(`owner_id`, `id`),
	CONSTRAINT "bonus_hunts_status" CHECK("bonus_hunts"."status" in ('collecting','opening','completed','archived')),
	CONSTRAINT "bonus_hunts_revision" CHECK("bonus_hunts"."revision" >= 0)
);
--> statement-breakpoint
CREATE INDEX `bonus_hunts_owner_date` ON `bonus_hunts` (`owner_id`,`created_at`);--> statement-breakpoint
CREATE TABLE `game_call_draws` (
	`channel_id` text NOT NULL,
	`operation_id` text NOT NULL,
	`drawn_at` text NOT NULL,
	`payload` text NOT NULL,
	`summary_payload` text NOT NULL,
	PRIMARY KEY(`channel_id`, `operation_id`)
);
--> statement-breakpoint
CREATE INDEX `game_call_draws_channel_date` ON `game_call_draws` (`channel_id`,`drawn_at`);--> statement-breakpoint
CREATE TABLE `game_call_pools` (
	`channel_id` text PRIMARY KEY NOT NULL,
	`revision` integer NOT NULL,
	`payload` text NOT NULL,
	CONSTRAINT "game_call_pools_revision" CHECK("game_call_pools"."revision" >= 0)
);
--> statement-breakpoint
CREATE TABLE `giveaway_draws` (
	`channel_id` text NOT NULL,
	`id` text NOT NULL,
	`pool_id` text NOT NULL,
	`winner_id` text NOT NULL,
	`drawn_at` text NOT NULL,
	`payload` text NOT NULL,
	`summary` text NOT NULL,
	PRIMARY KEY(`channel_id`, `id`)
);
--> statement-breakpoint
CREATE INDEX `giveaway_draws_pool_winner` ON `giveaway_draws` (`channel_id`,`pool_id`,`winner_id`);--> statement-breakpoint
CREATE INDEX `giveaway_draws_history` ON `giveaway_draws` (`channel_id`,`drawn_at`);--> statement-breakpoint
CREATE TABLE `giveaway_entries` (
	`channel_id` text NOT NULL,
	`user_id` text NOT NULL,
	`name` text NOT NULL,
	`entered_at` text NOT NULL,
	`latest_at` text NOT NULL,
	`latest_id` text NOT NULL,
	PRIMARY KEY(`channel_id`, `user_id`)
);
--> statement-breakpoint
CREATE TABLE `giveaway_moderation` (
	`channel_id` text NOT NULL,
	`user_id` text NOT NULL,
	`action` text NOT NULL,
	`at` text NOT NULL,
	`event_id` text NOT NULL,
	PRIMARY KEY(`channel_id`, `user_id`)
);
--> statement-breakpoint
CREATE TABLE `giveaway_operations` (
	`channel_id` text NOT NULL,
	`id` text NOT NULL,
	`actor_id` text NOT NULL,
	`at` text NOT NULL,
	`request` text NOT NULL,
	`payload` text NOT NULL,
	`announcement` text NOT NULL,
	PRIMARY KEY(`channel_id`, `id`)
);
--> statement-breakpoint
CREATE INDEX `giveaway_operations_history` ON `giveaway_operations` (`channel_id`,`at`);--> statement-breakpoint
CREATE TABLE `giveaway_pools` (
	`channel_id` text PRIMARY KEY NOT NULL,
	`revision` integer NOT NULL,
	`payload` text NOT NULL
);
--> statement-breakpoint
CREATE TABLE `host_members` (
	`user_id` text PRIMARY KEY NOT NULL,
	`revision` integer NOT NULL,
	`payload` text NOT NULL,
	CONSTRAINT "host_members_revision" CHECK("host_members"."revision" >= 0)
);
--> statement-breakpoint
CREATE TABLE `host_owner` (
	`slot` integer PRIMARY KEY NOT NULL,
	`user_id` text NOT NULL,
	`revision` text NOT NULL,
	`payload` text NOT NULL,
	CONSTRAINT "host_owner_single" CHECK("host_owner"."slot" = 1)
);
--> statement-breakpoint
CREATE UNIQUE INDEX `host_owner_user_id_unique` ON `host_owner` (`user_id`);--> statement-breakpoint
CREATE TABLE `hunt_game_catalog` (
	`slug` text PRIMARY KEY NOT NULL,
	`game_payload` text,
	`listed` integer NOT NULL,
	`seen_at` text NOT NULL
);
--> statement-breakpoint
CREATE TABLE `hunt_overlays` (
	`owner_id` text PRIMARY KEY NOT NULL,
	`revision` integer NOT NULL,
	`target_hunt_id` text,
	`settings_payload` text NOT NULL,
	`token_digest` text,
	`credential_payload` text,
	CONSTRAINT "hunt_overlays_revision" CHECK("hunt_overlays"."revision" >= 0),
	CONSTRAINT "hunt_overlays_credential" CHECK(("hunt_overlays"."token_digest" IS NULL) = ("hunt_overlays"."credential_payload" IS NULL))
);
--> statement-breakpoint
CREATE UNIQUE INDEX `hunt_overlays_token_digest_unique` ON `hunt_overlays` (`token_digest`);--> statement-breakpoint
CREATE TABLE `bets` (
	`owner_id` text NOT NULL,
	`id` text NOT NULL,
	`game` text NOT NULL,
	`provider` text NOT NULL,
	`amount_units` integer NOT NULL,
	`payout_units` integer NOT NULL,
	`multiplier` text NOT NULL,
	`currency` text NOT NULL,
	`status` text NOT NULL,
	`created_at` text NOT NULL,
	`updated_at` text NOT NULL,
	PRIMARY KEY(`owner_id`, `id`),
	CONSTRAINT "bets_positive_stake" CHECK("bets"."amount_units" > 0 and "bets"."amount_units" <= 9007199254740991),
	CONSTRAINT "bets_nonnegative_payout" CHECK("bets"."payout_units" >= 0 and "bets"."payout_units" <= 9007199254740991),
	CONSTRAINT "bets_known_status" CHECK("bets"."status" in ('complete', 'pending', 'rollback')),
	CONSTRAINT "bets_known_currency" CHECK("bets"."currency" in ('USD', 'ARS', 'AUD', 'BRL', 'CAD', 'CHF', 'CNY', 'DKK', 'EUR', 'GBP', 'HKD', 'JPY', 'MXN', 'PHP', 'RUB', 'SEK', 'SGD', 'TRY'))
);
--> statement-breakpoint
CREATE INDEX `bets_owner_currency_date` ON `bets` (`owner_id`,`currency`,`created_at`);--> statement-breakpoint
CREATE INDEX `bets_owner_game_date` ON `bets` (`owner_id`,`provider`,`game`,`created_at`);--> statement-breakpoint
CREATE INDEX `bets_owner_date` ON `bets` (`owner_id`,`created_at`);--> statement-breakpoint
CREATE TABLE `fx_quotes` (
	`provider` text NOT NULL,
	`date` text NOT NULL,
	`currency` text NOT NULL,
	`usd_rate` text NOT NULL,
	`fetched_at` text NOT NULL,
	PRIMARY KEY(`provider`, `date`, `currency`)
);
--> statement-breakpoint
CREATE TABLE `imports` (
	`owner_id` text NOT NULL,
	`hash` text NOT NULL,
	`filename` text NOT NULL,
	`imported_at` text NOT NULL,
	`summary_json` text NOT NULL,
	PRIMARY KEY(`owner_id`, `hash`)
);
--> statement-breakpoint
CREATE INDEX `imports_owner_date` ON `imports` (`owner_id`,`imported_at`);--> statement-breakpoint
CREATE TABLE `twitch_accounts` (
	`user_id` text PRIMARY KEY NOT NULL,
	`profile_id` text NOT NULL,
	`revision` text NOT NULL,
	`payload` text NOT NULL
);
--> statement-breakpoint
CREATE UNIQUE INDEX `twitch_accounts_profile_id_unique` ON `twitch_accounts` (`profile_id`);--> statement-breakpoint
CREATE TABLE `twitch_chat_log_deletions` (
	`channel_id` text NOT NULL,
	`message_id` text NOT NULL,
	`expires_at` text NOT NULL,
	PRIMARY KEY(`channel_id`, `message_id`)
);
--> statement-breakpoint
CREATE INDEX `twitch_chat_log_deletions_age` ON `twitch_chat_log_deletions` (`expires_at`);--> statement-breakpoint
CREATE TABLE `twitch_chat_log_state` (
	`actor_id` text PRIMARY KEY NOT NULL,
	`generation` integer DEFAULT 0 NOT NULL,
	`messages` integer DEFAULT 0 NOT NULL,
	`bytes` integer DEFAULT 0 NOT NULL,
	`gaps` integer DEFAULT 0 NOT NULL,
	`last_gap_at` text,
	`blocked` integer DEFAULT 0 NOT NULL
);
--> statement-breakpoint
CREATE TABLE `twitch_chat_logs` (
	`id` integer PRIMARY KEY AUTOINCREMENT NOT NULL,
	`actor_id` text NOT NULL,
	`channel_id` text NOT NULL,
	`message_id` text NOT NULL,
	`user_id` text NOT NULL,
	`login` text NOT NULL,
	`received_at` text NOT NULL,
	`text` text NOT NULL,
	`payload` text NOT NULL,
	`bytes` integer NOT NULL
);
--> statement-breakpoint
CREATE UNIQUE INDEX `twitch_chat_logs_message` ON `twitch_chat_logs` (`actor_id`,`channel_id`,`message_id`);--> statement-breakpoint
CREATE INDEX `twitch_chat_logs_channel` ON `twitch_chat_logs` (`actor_id`,`channel_id`,`id`);--> statement-breakpoint
CREATE INDEX `twitch_chat_logs_user` ON `twitch_chat_logs` (`actor_id`,`user_id`,`id`);--> statement-breakpoint
CREATE INDEX `twitch_chat_logs_age` ON `twitch_chat_logs` (`actor_id`,`received_at`);--> statement-breakpoint
CREATE TABLE `twitch_chat_preferences` (
	`actor_id` text PRIMARY KEY NOT NULL,
	`revision` integer NOT NULL,
	`payload` text NOT NULL
);
--> statement-breakpoint
CREATE TABLE `twitch_chat_watches` (
	`actor_id` text NOT NULL,
	`channel_id` text NOT NULL,
	`payload` text NOT NULL,
	PRIMARY KEY(`actor_id`, `channel_id`)
);
--> statement-breakpoint
CREATE TABLE `twitch_sessions` (
	`digest` text PRIMARY KEY NOT NULL,
	`user_id` text NOT NULL,
	`expires_at` integer NOT NULL,
	FOREIGN KEY (`user_id`) REFERENCES `twitch_accounts`(`user_id`) ON UPDATE no action ON DELETE cascade
);
--> statement-breakpoint
CREATE INDEX `twitch_sessions_user` ON `twitch_sessions` (`user_id`);--> statement-breakpoint
CREATE TABLE `wallet_imports` (
	`owner_id` text NOT NULL,
	`hash` text NOT NULL,
	`kind` text NOT NULL,
	`filename` text NOT NULL,
	`imported_at` text NOT NULL,
	`payload` text NOT NULL,
	PRIMARY KEY(`owner_id`, `hash`, `kind`)
);
--> statement-breakpoint
CREATE TABLE `wallet_revisions` (
	`owner_id` text NOT NULL,
	`id` text NOT NULL,
	`imported_at` text NOT NULL,
	`payload` text NOT NULL
);
--> statement-breakpoint
CREATE TABLE `wallet_settings` (
	`owner_id` text PRIMARY KEY NOT NULL,
	`payload` text NOT NULL
);
--> statement-breakpoint
CREATE TABLE `wallet_transactions` (
	`owner_id` text NOT NULL,
	`id` text NOT NULL,
	`payload` text NOT NULL,
	PRIMARY KEY(`owner_id`, `id`)
);
