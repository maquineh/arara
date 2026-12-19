//! Contrato de persistência com Oracle Client e schema de teste exclusivo.
#![cfg(all(feature = "audit", feature = "oracle"))]

use arara::{
    App, Inject,
    audit::{Audit, AuditEntry, AuditLog, AuditRequest},
    axum::{
        Extension,
        body::Body,
        http::{Request, StatusCode},
    },
    db::Oracle,
    orm::{Database, Executor, Model, Result, Statement},
};
use tower::ServiceExt;

#[derive(Model)]
#[arara(table = "arara_audit_orders", crate_path = "arara::orm")]
struct Order {
    #[arara(generated)]
    id: i64,
    quantity: i32,
}

async fn order(ctx: Inject<AuditRequest>, Extension(db): Extension<Database>) -> StatusCode {
    let result = db
        .transaction(async |tx| {
            ctx.identify("default", None, "test-issuer\0test-person")?;
            let saved = tx
                .model::<Order>()
                .create(&Order { id: 0, quantity: 2 })
                .await?;
            ctx.record(tx, "created", "orders", saved.id).await
        })
        .await;
    if result.is_ok() {
        StatusCode::CREATED
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    }
}

#[tokio::test]
#[ignore = "Oracle Client, ARARA_ORM_TEST=1 e schema descartável com DDL"]
async fn oracle_audit_transaction() -> Result<()> {
    assert_eq!(std::env::var("ARARA_ORM_TEST").as_deref(), Ok("1"));
    let db = Database::from_oracle(Oracle::from_env().await?);
    let log = AuditLog::new(db.clone(), "default", None)?;
    let plan = log.plan().await?;
    let orders = db.plan_migration::<Order>().await?;
    // Recuse a execução se qualquer tabela já existir.
    for migration in [&plan, &orders] {
        assert_eq!(migration.statements.len(), 1);
        assert!(migration.statements[0].starts_with("CREATE TABLE "));
    }
    assert_eq!(log.migrate().await?, plan);
    assert!(log.plan().await?.is_empty());
    assert!(log.migrate().await?.is_empty());
    assert_eq!(db.auto_migrate::<Order>().await?, orders);
    let app = App::new().orm(db.clone()).post("/orders", order);
    let api = Audit::new(vec![log], &[4; 32])?.install(app).into_router();
    let request = || Request::post("/orders").body(Body::empty()).unwrap();
    let response = api.clone().oneshot(request()).await.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let entry = db.model::<AuditEntry>().first().await?.unwrap();
    let order = db.model::<Order>().first().await?.unwrap();
    assert_eq!(entry.request_id, response.headers()["x-request-id"]);
    assert_eq!(entry.record_id, order.id);
    assert_eq!(entry.actor_id.len(), 64);
    assert_eq!(entry.tenant_id, "default");
    assert_eq!(entry.action_name, "created");
    assert_eq!(entry.outcome, "committed");

    // Após o primeiro INSERT, impeça apenas a segunda gravação de auditoria.
    db.run(Statement::new(
        format!(
            "ALTER TABLE arara_audit ADD CONSTRAINT arara_audit_first CHECK (record_id = {})",
            order.id
        ),
        vec![],
        vec![],
    ))
    .await?;
    let failed = api.oneshot(request()).await.unwrap();
    assert_eq!(failed.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(db.model::<Order>().count().await?, 1);
    assert_eq!(db.model::<AuditEntry>().count().await?, 1);
    for table in [Order::TABLE, AuditEntry::TABLE] {
        db.run(Statement::new(
            format!("DROP TABLE {table} PURGE"),
            vec![],
            vec![],
        ))
        .await?;
    }
    Ok(())
}
