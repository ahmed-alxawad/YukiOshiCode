-- Generated from packages/core/src/database/migration/ for 20260603001617_session_message_projection_indexes. Do not edit.
DROP INDEX IF EXISTS `session_message_session_idx`;

DROP INDEX IF EXISTS `session_message_session_type_idx`;

CREATE INDEX `event_aggregate_seq_idx` ON `event` (`aggregate_id`,`seq`);

CREATE INDEX `session_message_session_time_created_id_idx` ON `session_message` (`session_id`,`time_created`,`id`);

CREATE INDEX `session_message_session_type_time_created_id_idx` ON `session_message` (`session_id`,`type`,`time_created`,`id`);
