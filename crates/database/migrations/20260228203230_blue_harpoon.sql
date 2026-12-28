-- Generated from packages/core/src/database/migration/ for 20260228203230_blue_harpoon. Do not edit.
CREATE TABLE `account` (
          `id` text PRIMARY KEY,
          `email` text NOT NULL,
          `url` text NOT NULL,
          `access_token` text NOT NULL,
          `refresh_token` text NOT NULL,
          `token_expiry` integer,
          `selected_org_id` text,
          `time_created` integer NOT NULL,
          `time_updated` integer NOT NULL
        );

CREATE TABLE `account_state` (
          `id` integer PRIMARY KEY NOT NULL,
          `active_account_id` text,
          FOREIGN KEY (`active_account_id`) REFERENCES `account`(`id`) ON UPDATE no action ON DELETE set null
        );
