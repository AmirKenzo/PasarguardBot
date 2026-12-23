use anyhow::Context;
use sqlx::{Executor, MySqlConnection};

use crate::schema;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action<'a> {
    CreateTable,
    RenameTable { to: &'a str },
    AddColumn(&'a str),
    RenameColumn { from: &'a str },
    DropColumn(&'a str),
    CreateIndex(&'a str),
    DropIndex(&'a str),
    Repeatable,
}

#[derive(Debug, Clone, Copy)]
pub struct Statement<'a> {
    pub sql: &'a str,
    pub table: &'a str,
    pub action: Action<'a>,
}

impl<'a> Statement<'a> {
    fn parse(sql: &'a str) -> Option<Self> {
        let code_start = sql
            .split_inclusive('\n')
            .take_while(|line| line.starts_with("--") || line.trim().is_empty())
            .map(str::len)
            .sum();
        let sql = sql[code_start..].trim();
        let words: Vec<&str> = sql
            .split_whitespace()
            .take(8)
            .map(|word| word.trim_matches('`'))
            .collect();
        let (table, action) = match *words.as_slice() {
            ["CREATE", "TABLE", table, ..] => (table, Action::CreateTable),
            ["RENAME", "TABLE", table, "TO", to] => (table, Action::RenameTable { to }),
            ["ALTER", "TABLE", table, "ADD", "COLUMN", column, ..] => (table, Action::AddColumn(column)),
            ["ALTER", "TABLE", table, "CHANGE", "COLUMN", from, ..] => (table, Action::RenameColumn { from }),
            ["ALTER", "TABLE", table, "DROP", "COLUMN", column] => (table, Action::DropColumn(column)),
            ["ALTER", "TABLE", table, "MODIFY", "COLUMN", ..] => (table, Action::Repeatable),
            ["CREATE", "INDEX", index, "ON", table, ..]
            | ["CREATE", "UNIQUE", "INDEX", index, "ON", table, ..] => (table, Action::CreateIndex(index)),
            ["DROP", "INDEX", index, "ON", table] => (table, Action::DropIndex(index)),
            ["UPDATE", table, ..] | ["DELETE", "FROM", table, ..] => (table, Action::Repeatable),
            _ => return None,
        };
        Some(Self { sql, table, action })
    }

    pub async fn run(&self, conn: &mut MySqlConnection) -> anyhow::Result<()> {
        if self.is_needed(conn).await? {
            conn.execute(self.sql)
                .await
                .with_context(|| format!("{:?} on table {} failed", self.action, self.table))?;
        }
        Ok(())
    }

    async fn is_needed(&self, conn: &mut MySqlConnection) -> sqlx::Result<bool> {
        let table = self.table;
        Ok(match self.action {
            Action::CreateTable => !schema::has_table(conn, table).await?,
            Action::RenameTable { to } => {
                schema::has_table(conn, table).await? && !schema::has_table(conn, to).await?
            }
            Action::AddColumn(column) => !schema::has_column(conn, table, column).await?,
            Action::RenameColumn { from: column } | Action::DropColumn(column) => {
                schema::has_column(conn, table, column).await?
            }
            Action::CreateIndex(index) => !schema::has_index(conn, table, index).await?,
            Action::DropIndex(index) => schema::has_index(conn, table, index).await?,
            Action::Repeatable => true,
        })
    }
}

pub fn parse_file(sql: &str) -> impl Iterator<Item = anyhow::Result<Statement<'_>>> {
    sql.split(';')
        .filter(|part| !part.trim().is_empty())
        .map(|part| Statement::parse(part).with_context(|| format!("unsupported statement: {}", part.trim())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_table_and_action() {
        let sql = "-- why\nALTER TABLE `user` ADD COLUMN a INT;\nCREATE UNIQUE INDEX i ON t (`key`, b);\n\
                   RENAME TABLE a TO b;\nUPDATE t SET x = 1;\n";
        let parsed: Vec<_> = parse_file(sql)
            .map(|statement| statement.map(|s| (s.table, s.action)).unwrap())
            .collect();
        assert_eq!(
            parsed,
            [
                ("user", Action::AddColumn("a")),
                ("t", Action::CreateIndex("i")),
                ("a", Action::RenameTable { to: "b" }),
                ("t", Action::Repeatable),
            ]
        );
    }

    #[test]
    fn rejects_unknown_statements() {
        assert!(parse_file("TRUNCATE TABLE t;\n").next().unwrap().is_err());
    }
}
