CREATE TABLE `host_preferences` (
	`slot` integer PRIMARY KEY NOT NULL,
	`revision` integer NOT NULL,
	`payload` text NOT NULL,
	CONSTRAINT "host_preferences_revision" CHECK("host_preferences"."revision" > 0)
);
