//! What the migrations do with a database that is already in use.

mod support;

use backend::database::{Database, POSTGRES_MIGRATIONS, SQLITE_MIGRATIONS};
use sqlx::{PgPool, migrate::Migrator};

#[sqlx::test(migrations = false)]
async fn environments_get_a_key(database: PgPool) {
    POSTGRES_MIGRATIONS.run_to(4, &database).await.unwrap();
    let query = "insert into approvals (repo_id, repo_owner, repo_name, environment, sha,
            requested_by_id, requested_by_login, requested_by_avatar)
         values (1, 'acme', 'web', 'Production', 'x', 1, 'a', 'a')";
    sqlx::query(query).execute(&database).await.unwrap();

    POSTGRES_MIGRATIONS.run(&database).await.unwrap();
    let query = "select environment || ' ' || environment_key from approvals";
    let names: String = sqlx::query_scalar(query).fetch_one(&database).await.unwrap();
    assert_eq!(names, "Production production");
}

/// Both kinds of database have the same tables, columns and indexes.
#[sqlx::test(migrator = "backend::database::POSTGRES_MIGRATIONS")]
async fn both_databases_look_the_same(database: PgPool) {
    let newest = |migrator: &Migrator| migrator.iter().map(|each| each.version).max();
    assert_eq!(newest(&POSTGRES_MIGRATIONS), newest(&SQLITE_MIGRATIONS));

    type Column = (String, String, bool, String);
    let postgres: Vec<Column> = sqlx::query_as(
        "select table_name::text, column_name::text, is_nullable = 'NO',
            case data_type when 'bigint' then 'INTEGER' when 'boolean' then 'INTEGER'
                when 'bytea' then 'BLOB' else 'TEXT' end
         from information_schema.columns
         where table_schema = 'public' and table_name <> '_sqlx_migrations' order by 1, 2",
    )
    .fetch_all(&database)
    .await
    .unwrap();
    let (_folder, Database::Sqlite(sqlite)) = support::database::sqlite().await else { panic!() };
    let mut columns: Vec<Column> = sqlx::query_as(
        r#"select tables.name, columns.name, columns."notnull", upper(columns.type)
           from sqlite_schema tables, pragma_table_info(tables.name) columns
           where tables.type = 'table' and tables.name not like '\_sqlx%' escape '\'
               and tables.name not like 'sqlite%'"#,
    )
    .fetch_all(&sqlite.pool)
    .await
    .unwrap();
    columns.sort();
    let mut postgres = postgres;
    postgres.sort();
    assert!(postgres.len() > 50);
    assert_eq!(columns, postgres);

    // Indexes that belong to a primary key or a unique column have other names.
    let query = "select indexname::text from pg_indexes where schemaname = 'public'
            and indexname not like '%_pkey' and indexname not like '%_key' order by 1";
    let postgres: Vec<String> = sqlx::query_scalar(query).fetch_all(&database).await.unwrap();
    let query = "select name from sqlite_schema where type = 'index'
            and name not like 'sqlite%' order by 1";
    let sqlite: Vec<String> = sqlx::query_scalar(query).fetch_all(&sqlite.pool).await.unwrap();
    assert_eq!(sqlite, postgres);
}
