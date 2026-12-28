-- Generated from packages/core/src/database/migration/ for 20261120004954_machine-key. Do not edit.
ALTER TABLE `machine` ADD `key` text;

CREATE UNIQUE INDEX `machine_key_idx` ON `machine` (`key`);
