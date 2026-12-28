DROP TABLE `session_message`;

ALTER TABLE `__new_session_message` RENAME TO `session_message`;

CREATE UNIQUE INDEX `session_message_session_seq_idx` ON `session_message` (`session_id`,`seq`);

CREATE INDEX `session_message_session_type_seq_idx` ON `session_message` (`session_id`,`type`,`seq`);

CREATE INDEX `session_message_session_time_created_id_idx` ON `session_message` (`session_id`,`time_created`,`id`);

CREATE INDEX `session_message_time_created_idx` ON `session_message` (`time_created`);

CREATE INDEX `session_pending_session_delivery_seq_idx` ON `session_pending` (`session_id`,`delivery`,`admitted_seq`);

CREATE UNIQUE INDEX `session_pending_session_compaction_idx` ON `session_pending` (`session_id`) WHERE "session_pending"."type" = 'compaction';

CREATE UNIQUE INDEX `session_pending_session_admitted_seq_idx` ON `session_pending` (`session_id`,`admitted_seq`);

CREATE INDEX `session_v2_project_idx` ON `session_v2` (`project_id`);

CREATE INDEX `session_v2_workspace_idx` ON `session_v2` (`workspace_id`);

CREATE INDEX `session_v2_parent_idx` ON `session_v2` (`parent_id`);

CREATE INDEX `session_v2_time_suspended_idx` ON `session_v2` (`time_suspended`) WHERE "session_v2"."time_suspended" is not null;

DROP TABLE `data_migration`;

DROP TABLE `session_context_epoch`;

DROP TABLE `session_input`;
