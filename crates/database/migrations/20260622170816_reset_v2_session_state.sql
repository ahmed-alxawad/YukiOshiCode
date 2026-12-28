-- Generated from packages/core/src/database/migration/ for 20260622170816_reset_v2_session_state. Do not edit.
DELETE FROM `session_context_epoch`;

DELETE FROM `session_input`;

DELETE FROM `session_message`;

DELETE FROM `event`;

DELETE FROM `event_sequence`;
