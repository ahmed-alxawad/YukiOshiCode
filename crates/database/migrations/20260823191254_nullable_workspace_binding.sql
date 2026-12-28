-- Generated from packages/core/src/database/migration/ for 20260823191254_nullable_workspace_binding. Do not edit.
CREATE TABLE `__new_workspace` (
          `id` text PRIMARY KEY,
          `provider` text NOT NULL,
          `binding` text,
          `created_at` integer NOT NULL,
          `last_used_at` integer NOT NULL
        );

INSERT INTO `__new_workspace`(`id`, `provider`, `binding`, `created_at`, `last_used_at`) SELECT `id`, `provider`, `binding`, `created_at`, `last_used_at` FROM `workspace`;

DROP TABLE `workspace`;

ALTER TABLE `__new_workspace` RENAME TO `workspace`;
