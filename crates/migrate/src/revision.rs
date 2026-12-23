use sqlx::MySqlConnection;

use crate::legacy_secrets::LegacySecrets;
use crate::schema;
use crate::statement::{Action, Statement, parse_file};
use crate::steps::DataStep;

pub struct Revision {
    pub id: &'static str,
    pub steps: &'static [Step],
}

pub enum Step {
    Sql(&'static str),
    SqlOnExistingTables(&'static str),
    Data(DataStep),
}

impl Revision {
    pub async fn apply(&self, conn: &mut MySqlConnection, secrets: &LegacySecrets) -> anyhow::Result<()> {
        for step in self.steps {
            step.run(conn, secrets).await?;
        }
        Ok(())
    }

    pub fn created_tables(&self) -> impl Iterator<Item = &'static str> {
        self.steps
            .iter()
            .filter_map(Step::sql)
            .flat_map(parse_file)
            .flatten()
            .filter(|statement| statement.action == Action::CreateTable)
            .map(|statement| statement.table)
    }
}

impl Step {
    pub fn sql(&self) -> Option<&'static str> {
        match self {
            Self::Sql(sql) | Self::SqlOnExistingTables(sql) => Some(sql),
            Self::Data(_) => None,
        }
    }

    pub async fn run(&self, conn: &mut MySqlConnection, secrets: &LegacySecrets) -> anyhow::Result<()> {
        match self {
            Self::Sql(sql) => {
                for statement in parse_file(sql) {
                    statement?.run(conn).await?;
                }
            }
            Self::SqlOnExistingTables(sql) => {
                for statement in parse_file(sql) {
                    let statement: Statement = statement?;
                    if schema::has_table(conn, statement.table).await? {
                        statement.run(conn).await?;
                    }
                }
            }
            Self::Data(step) => step.run(conn, secrets).await?,
        }
        Ok(())
    }
}
