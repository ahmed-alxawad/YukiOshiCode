-- Generated from packages/core/src/database/migration/ for 20260605042240_add_context_epoch_agent. Do not edit.
ALTER TABLE `session_context_epoch` ADD `agent` text DEFAULT 'build' NOT NULL;
