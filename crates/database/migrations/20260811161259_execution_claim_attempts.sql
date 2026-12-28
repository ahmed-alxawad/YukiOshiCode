-- Generated from packages/core/src/database/migration/ for 20260811161259_execution_claim_attempts. Do not edit.
ALTER TABLE `session_v2` ADD `resume_attempts` integer DEFAULT 0 NOT NULL;
