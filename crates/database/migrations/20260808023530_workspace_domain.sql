-- Generated from packages/core/src/database/migration/ for 20260808023530_workspace_domain. Do not edit.
DROP TABLE `workspace`;

CREATE TABLE `workspace` (
          `id` text PRIMARY KEY,
          `provider` text NOT NULL,
          `binding` text NOT NULL,
          `created_at` integer NOT NULL,
          `last_used_at` integer NOT NULL
        );
