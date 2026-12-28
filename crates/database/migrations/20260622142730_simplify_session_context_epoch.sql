-- Generated from packages/core/src/database/migration/ for 20260622142730_simplify_session_context_epoch. Do not edit.
ALTER TABLE `session_context_epoch` DROP COLUMN `agent`;

ALTER TABLE `session_context_epoch` DROP COLUMN `replacement_seq`;

ALTER TABLE `session_context_epoch` DROP COLUMN `revision`;
