-- Generated from packages/core/src/database/migration/ for 20261125002931_artifact-provider. Do not edit.
ALTER TABLE `artifact` ADD `visibility` text;

ALTER TABLE `artifact` ADD `destination` text;

ALTER TABLE `artifact` ADD `manifest` text DEFAULT '{"spa":false,"bindings":[],"crons":[]}' NOT NULL;

ALTER TABLE `artifact` ADD `receipt` text;

UPDATE `artifact` SET `visibility` = 'private' WHERE `provider` = 'console';

UPDATE `artifact` SET `visibility` = 'local', `destination` = 'local' WHERE `provider` = 'local';
