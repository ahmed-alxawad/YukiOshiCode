-- Generated from packages/core/src/database/migration/ for 20260923013825_project_time_active. Do not edit.
ALTER TABLE `project` ADD `time_active` integer DEFAULT 0 NOT NULL;

UPDATE `project` SET `time_active` = `time_updated`;
