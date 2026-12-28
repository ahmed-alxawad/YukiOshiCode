-- Generated from packages/core/src/database/migration/ for 20260511000411_data_migration_state. Do not edit.
CREATE TABLE `data_migration` (
          `name` text PRIMARY KEY,
          `time_completed` integer NOT NULL
        );
