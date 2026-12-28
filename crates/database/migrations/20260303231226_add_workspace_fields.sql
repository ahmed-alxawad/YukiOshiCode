-- Generated from packages/core/src/database/migration/ for 20260303231226_add_workspace_fields. Do not edit.
ALTER TABLE `workspace` ADD `type` text NOT NULL;

ALTER TABLE `workspace` ADD `name` text;

ALTER TABLE `workspace` ADD `directory` text;

ALTER TABLE `workspace` ADD `extra` text;

ALTER TABLE `workspace` DROP COLUMN `config`;
