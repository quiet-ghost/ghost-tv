-- Saved chat logs: a full-text index over message text, and stored sizes as `ChatLogSize.row` counts them.
-- External content: the index reads text from `twitch_chat_logs` by `id`; `local-chat-logs.ts` writes and deletes
-- index entries in the same transaction as the rows they index (drizzle-kit cannot express FTS5).
CREATE VIRTUAL TABLE `twitch_chat_logs_fts` USING fts5(
  text,
  content = 'twitch_chat_logs',
  content_rowid = 'id',
  tokenize = 'unicode61 remove_diacritics 2'
);
--> statement-breakpoint
INSERT INTO `twitch_chat_logs_fts` (`twitch_chat_logs_fts`) VALUES ('rebuild');
--> statement-breakpoint
UPDATE `twitch_chat_logs` SET `bytes` = length(CAST(`payload` AS BLOB)) + 2 * length(CAST(`text` AS BLOB)) + 256;
--> statement-breakpoint
UPDATE `twitch_chat_log_state` SET
  `messages` = (SELECT count(*) FROM `twitch_chat_logs` WHERE `actor_id` = `twitch_chat_log_state`.`actor_id`),
  `bytes` = (SELECT coalesce(sum(`bytes`), 0) FROM `twitch_chat_logs` WHERE `actor_id` = `twitch_chat_log_state`.`actor_id`);
