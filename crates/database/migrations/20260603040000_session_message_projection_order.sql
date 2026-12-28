-- Generated from packages/core/src/database/migration/ for 20260603040000_session_message_projection_order. Do not edit.
DELETE FROM `session_message`;

ALTER TABLE `session_message` ADD COLUMN `seq` integer NOT NULL;

DROP INDEX IF EXISTS `session_message_session_type_time_created_id_idx`;

CREATE INDEX `session_message_session_seq_idx` ON `session_message` (`session_id`,`seq`);

CREATE INDEX `session_message_session_type_seq_idx` ON `session_message` (`session_id`,`type`,`seq`);
