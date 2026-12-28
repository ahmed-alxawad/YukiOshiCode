-- Generated from packages/core/src/database/migration/ for 20261206082423_codemode_repl_metadata. Do not edit.
ALTER TABLE `codemode_repl_session` ADD `metadata` text;

ALTER TABLE `codemode_repl_session` DROP COLUMN `mode_key`;

ALTER TABLE `codemode_repl_session` DROP COLUMN `binding_names`;
