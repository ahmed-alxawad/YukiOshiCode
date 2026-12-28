-- Generated from packages/core/src/database/migration/ for 20261203211648_session_parent_time_updated. Do not edit.
DROP INDEX IF EXISTS `session_v2_parent_idx`;

CREATE INDEX `session_v2_parent_time_updated_idx` ON `session_v2` (`parent_id`,`time_updated`);
