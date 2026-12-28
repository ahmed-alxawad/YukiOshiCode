import type { DatabaseMigration } from "../migration.js"

const migration: DatabaseMigration.Migration = {
  id: "20261226000000_session_claim_owner",
  statements: [`ALTER TABLE \`session_v2\` ADD \`claim_owner\` text;`, `ALTER TABLE \`job\` ADD \`owner\` text;`],
}

export default migration
