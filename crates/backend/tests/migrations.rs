//! What the migrations do with a database that is already in use.

use sqlx::PgPool;

#[sqlx::test(migrations = false)]
async fn environments_get_a_key(database: PgPool) {
    backend::database::MIGRATIONS.run_to(4, &database).await.unwrap();
    let query = "insert into approvals (repo_id, repo_owner, repo_name, environment, sha,
            requested_by_id, requested_by_login, requested_by_avatar)
         values (1, 'acme', 'web', 'Production', 'x', 1, 'a', 'a')";
    sqlx::query(query).execute(&database).await.unwrap();

    backend::database::MIGRATIONS.run(&database).await.unwrap();
    let query = "select environment || ' ' || environment_key from approvals";
    let names: String = sqlx::query_scalar(query).fetch_one(&database).await.unwrap();
    assert_eq!(names, "Production production");
}
