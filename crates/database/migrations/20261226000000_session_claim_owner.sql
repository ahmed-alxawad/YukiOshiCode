-- Generated from packages/core/src/database/migration/ for 20261226000000_session_claim_owner. Do not edit.
ALTER TABLE `session_v2` ADD `claim_owner` text;

ALTER TABLE `job` ADD `owner` text;
