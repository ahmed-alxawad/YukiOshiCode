DROP INDEX IF EXISTS `session_project_idx`;

DROP INDEX IF EXISTS `session_workspace_idx`;

DROP INDEX IF EXISTS `session_parent_idx`;

DROP INDEX IF EXISTS `session_time_suspended_idx`;

ALTER TABLE `session` RENAME TO `session_v2`;

CREATE INDEX `session_v2_project_idx` ON `session_v2` (`project_id`);

CREATE INDEX `session_v2_workspace_idx` ON `session_v2` (`workspace_id`);

CREATE INDEX `session_v2_parent_idx` ON `session_v2` (`parent_id`);

CREATE INDEX `session_v2_time_suspended_idx` ON `session_v2` (`time_suspended`) WHERE "session_v2"."time_suspended" is not null;

DROP TABLE IF EXISTS `data_migration`;

DROP TABLE IF EXISTS `session_context_epoch`;

DROP TABLE IF EXISTS `session_input`;
