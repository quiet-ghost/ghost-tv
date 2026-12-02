CREATE TABLE `host_workspaces` (
	`id` text PRIMARY KEY NOT NULL,
	`origin` text NOT NULL,
	`payload` text NOT NULL
);
--> statement-breakpoint
CREATE UNIQUE INDEX `host_workspaces_origin_unique` ON `host_workspaces` (`origin`);