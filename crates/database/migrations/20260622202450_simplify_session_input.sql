-- Generated from packages/core/src/database/migration/ for 20260622202450_simplify_session_input. Do not edit.
DELETE FROM `session_context_epoch`;

DELETE FROM `session_input`;

DELETE FROM `session_message`;

DELETE FROM `event`;

DELETE FROM `event_sequence`;

UPDATE `session` SET `workspace_id` = NULL WHERE `workspace_id` IS NOT NULL;

DELETE FROM `workspace`;
