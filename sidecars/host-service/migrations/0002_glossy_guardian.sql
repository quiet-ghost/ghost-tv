CREATE TABLE `host_invites` (
	`id` text PRIMARY KEY NOT NULL,
	`code_digest` text NOT NULL,
	`expires_at` integer NOT NULL,
	`payload` text NOT NULL
);
--> statement-breakpoint
CREATE UNIQUE INDEX `host_invites_code_digest_unique` ON `host_invites` (`code_digest`);--> statement-breakpoint
CREATE INDEX `host_invites_expiry` ON `host_invites` (`expires_at`);--> statement-breakpoint
CREATE TABLE `host_sessions` (
	`digest` text PRIMARY KEY NOT NULL,
	`user_id` text NOT NULL,
	`created_at` integer NOT NULL,
	`last_seen_at` integer NOT NULL,
	FOREIGN KEY (`user_id`) REFERENCES `host_members`(`user_id`) ON UPDATE no action ON DELETE cascade
);
--> statement-breakpoint
CREATE INDEX `host_sessions_user` ON `host_sessions` (`user_id`);