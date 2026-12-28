//! Gives every workspace a name, rebuilding the table because SQLite cannot add a NOT NULL column with a default
//! this way. Workspaces from before names existed get an empty name.

use rusqlite::Transaction;

use super::has_column;
use crate::error::DatabaseError;
use crate::layout::Layout;

const CREATE_NEW: &str = "
        CREATE TABLE `__new_workspace` (
          `id` text PRIMARY KEY,
          `type` text NOT NULL,
          `name` text DEFAULT '' NOT NULL,
          `branch` text,
          `directory` text,
          `extra` text,
          `project_id` text NOT NULL,
          CONSTRAINT `fk_workspace_project_id_project_id_fk` FOREIGN KEY (`project_id`) REFERENCES `project`(`id`) ON DELETE CASCADE
        );
      ";

pub fn run(tx: &Transaction<'_>, _layout: &Layout) -> Result<(), DatabaseError> {
    let name = if has_column(tx, "workspace", "name")? { "`name`" } else { "''" };
    tx.execute_batch(CREATE_NEW)?;
    tx.execute_batch(&format!(
        "INSERT INTO `__new_workspace`(`id`, `type`, `branch`, `name`, `directory`, `extra`, `project_id`) SELECT `id`, `type`, `branch`, {name}, `directory`, `extra`, `project_id` FROM `workspace`;"
    ))?;
    tx.execute_batch("DROP TABLE `workspace`;")?;
    tx.execute_batch("ALTER TABLE `__new_workspace` RENAME TO `workspace`;")?;
    Ok(())
}
