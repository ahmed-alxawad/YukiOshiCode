-- Generated from packages/core/src/database/migration/ for 20260819222447_session_viewed_state. Do not edit.
ALTER TABLE `session_v2` ADD `time_idle` integer;

ALTER TABLE `session_v2` ADD `time_viewed` integer;

ALTER TABLE `session_v2` ADD `idle_outcome` text;
