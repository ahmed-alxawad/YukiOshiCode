-- Generated from packages/core/src/database/migration/ for 20261201211559_inbox_wake_on_restart. Do not edit.
ALTER TABLE `session_inbox` ADD `wake_on_restart` integer DEFAULT false NOT NULL;
