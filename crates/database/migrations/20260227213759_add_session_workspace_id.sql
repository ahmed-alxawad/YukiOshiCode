-- Generated from packages/core/src/database/migration/ for 20260227213759_add_session_workspace_id. Do not edit.
ALTER TABLE `session` ADD `workspace_id` text;

CREATE INDEX `session_workspace_idx` ON `session` (`workspace_id`);
