# Migrations

`upgrade` runs at every start and continues from the revision stored in `alembic_version`, the table the
Python bot uses. Both bots share the same revisions, so add every new one to Alembic too, with the same id.

To add a revision:

1. Write `sql/<id>_<name>.sql`, with a new 12 digit hex id.
2. Add it at the end of `CHAIN` in `src/chain.rs`. Never change or reorder released revisions.
3. If SQL is not enough, add a `DataStep` in `src/steps/`.
4. Update `tests/head_schema.sql` and `HEAD` in `src/tests.rs`.

MySQL commits every DDL statement on its own, so a start that is interrupted runs the whole revision again.
`src/statement.rs` skips statements whose result already exists; `UPDATE`, `DELETE` and `MODIFY COLUMN` always run
and must give the same result every time. A data step does its changes in one transaction. SQL files must not
contain `;` inside texts or comments.

The database tests run when `TEST_DATABASE_URL` points to a MariaDB server where databases can be created.
