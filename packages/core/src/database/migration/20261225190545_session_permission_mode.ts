import type { DatabaseMigration } from "../migration.js"

const migration: DatabaseMigration.Migration = {
  id: "20261225190545_session_permission_mode",
  statements: [`ALTER TABLE \`session_v2\` ADD \`permission_mode\` text;`],
}

export default migration
