-- Generated from packages/core/src/database/migration/ for 20261029165540_schedule_checks. Do not edit.
ALTER TABLE `schedule` ADD `check` text;

ALTER TABLE `schedule` ADD `checks` integer DEFAULT 0 NOT NULL;

ALTER TABLE `schedule` ADD `failures` integer DEFAULT 0 NOT NULL;

ALTER TABLE `schedule` ADD `state` text;
