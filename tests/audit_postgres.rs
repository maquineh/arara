//! Exercita os controllers gerados com dois schemas reais e um emissor local.
#![cfg(all(feature = "audit", feature = "crud", feature = "postgres"))]
use arara::{
    Inject, Json, Router,
    audit::{Audit, AuditEntry, AuditLog, AuditRequest},
    axum::{self, body::Body, http::Request, routing::get},
    crud::{Application, Crud, Options},
    db::Postgres,
    keycloak::Keycloak,
    openapi::{Field, Kind, Resource},
    orm::{Database, Executor, Model, Statement},
    tenant::Tenants,
    validation::{Validate, ValidationErrors},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode, get_current_timestamp};
use rsa::{RsaPrivateKey, pkcs1::EncodeRsaPrivateKey, traits::PublicKeyParts};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

#[derive(Serialize, Model)]
#[arara(table = "orders", crate_path = "arara::orm")]
struct Order {
    #[arara(generated)]
    id: i64,
    label: String,
}

#[derive(Deserialize)]
struct Input {
    label: String,
}

impl Validate for Input {
    fn validate(&self) -> Result<(), ValidationErrors> {
        let mut errors = ValidationErrors::default();
        errors.text("label", &self.label, 1, 128);
        errors.finish()
    }
}

impl Crud for Order {
    type Input = Input;
    const RESOURCE: Resource = Resource {
        name: "Order",
        path: "/orders",
        fields: &[Field {
            name: "label",
            kind: Kind::Text {
                min: 1,
                max: 128,
                email: false,
            },
        }],
    };

    fn from_input(id: i64, input: Input) -> Self {
        Self {
            id,
            label: input.label,
        }
    }
}

async fn issuer() -> (Keycloak, String) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let issuer = format!("http://{}/realms/test", listener.local_addr().unwrap());
    let auth = Keycloak::new(&issuer, "api", "app").unwrap();
    let key = RsaPrivateKey::new(&mut rand::rngs::OsRng, 2048).unwrap();
    let jwks = json!({"keys": [{
        "kty":"RSA", "alg":"RS256", "kid":"audit", "use":"sig",
        "n": URL_SAFE_NO_PAD.encode(key.n().to_bytes_be()),
        "e": URL_SAFE_NO_PAD.encode(key.e().to_bytes_be()),
    }]});
    let router = Router::new().route(
        "/realms/test/protocol/openid-connect/certs",
        get(move || async move { Json(jwks) }),
    );
    tokio::spawn(async { axum::serve(listener, router).await.unwrap() });
    let claims = json!({
        "sub":"secret-person", "iss":issuer, "aud":"api", "typ":"Bearer",
        "exp": get_current_timestamp() + 120,
        "resource_access":{"app":{"roles":["orders:read","orders:write","orders:delete","tenant:acme","tenant:bravo"]}}
    });
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("audit".to_owned());
    let key = key.to_pkcs1_der().unwrap();
    let jwt = encode(&header, &claims, &EncodingKey::from_rsa_der(key.as_bytes())).unwrap();
    (auth, format!("Bearer {jwt}"))
}

async fn call(
    api: &Router,
    token: &str,
    tenant: &str,
    method: &str,
    path: &str,
    expected: u16,
) -> String {
    let request = Request::builder()
        .uri(path)
        .method(method)
        .header("Authorization", token)
        .header("X-Tenant-ID", tenant)
        .header("Content-Type", "application/json")
        .body(Body::from(r#"{"label":"secret-customer"}"#))
        .unwrap();
    let response = api.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), expected, "{tenant} {method} {path}");
    response.headers()["x-request-id"]
        .to_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
#[ignore = "requer PostgreSQL descartável com permissão de criar schemas"]
async fn postgres_audit_crud_is_atomic_and_isolated_by_schema()
-> Result<(), Box<dyn std::error::Error>> {
    let db = Database::from_postgres(Postgres::from_env().await?);
    let first = format!("audit_a_{:016x}", rand::random::<u64>());
    let second = format!("audit_b_{:016x}", rand::random::<u64>());
    let tenants = Tenants::parse(&format!("acme:{first},bravo:{second}"))?;
    let mut logs = Vec::new();
    for tenant in tenants.iter() {
        let name = tenant.schema().unwrap();
        db.run(Statement::new(
            format!("CREATE SCHEMA {name}"),
            vec![],
            vec![],
        ))
        .await?;
        let log = AuditLog::new(db.clone(), tenant.id(), Some(name))?;
        let plan = log.plan().await?;
        assert_eq!(plan.statements.len(), 1);
        assert!(plan.statements[0].contains(&format!("{name}.arara_audit ")));
        assert_eq!(log.migrate().await?, plan);
        assert!(log.plan().await?.is_empty() && log.migrate().await?.is_empty());
        db.schema(name)?.auto_migrate::<Order>().await?;
        logs.push(log);
    }
    let records = Arc::new(Mutex::new(Vec::new()));
    let capture = records.clone();
    let audit = Audit::new(logs, &[8; 32])?.with_sink(move |record| {
        capture.lock().unwrap().push(record);
    });
    let (auth, token) = issuer().await;
    let app = Application::new("audit").resource::<Order>().into_app_with(
        db.clone(),
        auth,
        None,
        Options {
            tenants,
            ..Options::default()
        },
    );
    // Um handler próprio também deve abortar a transação se misturar schemas.
    let schema_a = first.clone();
    let schema_b = db.schema(&second)?;
    let app = app.post("/mismatch", move |ctx: Inject<AuditRequest>| async move {
        assert!(ctx.identify("acme", Some(schema_b.name()), "user").is_err());
        ctx.identify("acme", Some(&schema_a), "user").unwrap();
        let tx = schema_b.begin().await.unwrap();
        let row = tx
            .model::<Order>()
            .create(&Order {
                id: 0,
                label: "rollback".into(),
            })
            .await
            .unwrap();
        assert!(ctx.record(&tx, "created", "orders", row.id).await.is_err());
        assert!(tx.commit().await.is_err());
        axum::http::StatusCode::CONFLICT
    });
    let api = audit.install(app).into_router();
    let a = db.schema(&first)?;
    let b = db.schema(&second)?;
    call(&api, "", "acme", "POST", "/orders", 401).await;
    call(&api, &token, "secret-tenant", "POST", "/orders", 403).await;
    let created = call(&api, &token, "acme", "POST", "/orders", 201).await;
    call(&api, &token, "bravo", "POST", "/orders", 201).await;
    call(&api, &token, "acme", "GET", "/orders/1", 200).await;
    call(&api, &token, "acme", "PUT", "/orders/1", 200).await;
    call(&api, &token, "acme", "DELETE", "/orders/1", 204).await;
    call(&api, &token, "acme", "DELETE", "/orders/1", 404).await;
    let entries = a
        .model::<AuditEntry>()
        .order_by("action_name")
        .find()
        .await?;
    let other = b.model::<AuditEntry>().find().await?;
    assert_eq!(entries.len(), 3);
    assert_eq!(other.len(), 1);
    assert_eq!(entries[0].request_id, created);
    assert_eq!(entries[0].action_name, "created");
    assert_eq!(entries[1].action_name, "deleted");
    assert_eq!(entries[2].action_name, "updated");
    assert_eq!(other[0].tenant_id, "bravo");
    assert_ne!(other[0].actor_id, entries[0].actor_id);
    for entry in &entries {
        assert_eq!(entry.tenant_id, "acme");
        assert_eq!(entry.record_id, 1);
        assert_eq!(entry.resource_name, "orders");
        assert_eq!(entry.outcome, "committed");
        let records = records.lock().unwrap();
        let access = records
            .iter()
            .find(|r| r.request_id == entry.request_id)
            .unwrap();
        assert_eq!(Some(&entry.actor_id), access.actor_id.as_ref());
        assert_eq!(entry.http_method, access.method);
    }
    // A operação do domínio chega ao banco antes da falha intencional na trilha.
    db.run(Statement::new(format!(
        "ALTER TABLE {second}.arara_audit ADD CONSTRAINT reject_delete CHECK (action_name <> 'deleted')"
    ), vec![], vec![])).await?;
    call(&api, &token, "bravo", "DELETE", "/orders/1", 500).await;
    assert_eq!(b.model::<Order>().count().await?, 1);
    assert_eq!(b.model::<AuditEntry>().count().await?, 1);
    assert_eq!(a.model::<Order>().count().await?, 0);
    {
        let records = records.lock().unwrap();
        assert_eq!(records.len(), 9);
        assert_eq!(records[0].outcome, "denied");
        assert_eq!(records[1].outcome, "denied");
        assert_eq!(records[8].outcome, "error");
        let wire = serde_json::to_string(&(&*records, entries, other))?;
        assert!(!wire.contains("secret") && !wire.contains(&token));
    }
    call(&api, &token, "acme", "POST", "/mismatch", 409).await;
    assert_eq!(b.model::<Order>().count().await?, 1);
    assert_eq!(b.model::<AuditEntry>().count().await?, 1);
    for name in [first, second] {
        db.run(Statement::new(
            format!("DROP SCHEMA {name} CASCADE"),
            vec![],
            vec![],
        ))
        .await?;
    }
    Ok(())
}
