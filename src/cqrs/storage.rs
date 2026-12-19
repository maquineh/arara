//! Persistência via Arara ORM. A reserva de versão e as inserções sempre
//! pertencem à mesma transação. A tabela de eventos recebe apenas INSERT.
use super::{Error, EventStore, PAGE_SIZE, Projection, Record, Result, Versioned, valid};
use crate::orm::{
    self, Dialect, Executor, Json, Model, Query, Transaction, Value, automigrate::Plan,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Model)]
#[arara(table = "arara_streams")]
struct Head {
    id: String,
    tenant_id: String,
    stream_name: String,
    revision: i64,
}

#[derive(Model)]
#[arara(table = "arara_events")]
struct Entry {
    id: String,
    tenant_id: String,
    stream_name: String,
    revision: i64,
    recorded_ms: i64,
    payload: Json,
}

#[derive(Model)]
#[arara(table = "arara_views")]
pub(super) struct View {
    id: String,
    tenant_id: String,
    stream_name: String,
    view_name: String,
    pub(super) revision: i64,
    payload: Json,
}

impl View {
    pub(super) fn decode<P: Projection>(self) -> Result<Versioned<P>> {
        Ok(Versioned {
            version: self.revision,
            state: decode(self.payload)?,
        })
    }
}

// No Oracle o IS JSON do ORM exige uma raiz objeto/array. O envelope também
// permite que agregados usem escalares e enums sem parâmetros.
#[derive(Serialize, Deserialize)]
struct Envelope<T> {
    data: T,
}

fn encode<T: Serialize + DeserializeOwned>(value: &T, dialect: Dialect) -> Result<Json> {
    let payload = serde_json::to_value(Envelope { data: value }).map_err(|_| Error::Codec)?;
    let max = match dialect {
        Dialect::Oracle => 4000,
        Dialect::Postgres => 65_536,
    };
    if serde_json::to_vec(&payload)
        .map_err(|_| Error::Codec)?
        .len()
        > max
    {
        return Err(Error::Invalid("registro maior que o limite do banco"));
    }
    // Não grave um fato que o contrato atual já seria incapaz de reidratar.
    let _: Envelope<T> = serde_json::from_value(payload.clone()).map_err(|_| Error::Codec)?;
    Ok(payload)
}

fn decode<T: DeserializeOwned>(payload: Json) -> Result<T> {
    serde_json::from_value::<Envelope<T>>(payload)
        .map(|e| e.data)
        .map_err(|_| Error::Codec)
}

// Nomes validados não contêm ':'. Uma chave de tamanho fixo evita que a
// collation do banco confunda dois tenants que diferem apenas em capitalização.
fn key(tenant: &str, stream: &str) -> String {
    format!("{:x}", Sha256::digest(format!("{tenant}:{stream}")))
}

impl EventStore {
    /// Verifica o catálogo e retorna o DDL pendente, sem aplicá-lo.
    pub async fn plan(&self) -> orm::Result<Plan> {
        self.migration(false).await
    }

    /// Executa as migrations aditivas. Reserve uma etapa exclusiva de implantação.
    pub async fn migrate(&self) -> orm::Result<Plan> {
        self.migration(true).await
    }

    async fn model_plan<M: Model>(&self, apply: bool) -> orm::Result<Plan> {
        match (&self.schema, apply) {
            (Some(scope), true) => scope.auto_migrate::<M>().await,
            (Some(scope), false) => scope.plan_migration::<M>().await,
            (None, true) => self.db.auto_migrate::<M>().await,
            (None, false) => self.db.plan_migration::<M>().await,
        }
    }

    async fn migration(&self, apply: bool) -> orm::Result<Plan> {
        let mut plan = self.model_plan::<Head>(apply).await?;
        plan.statements
            .extend(self.model_plan::<Entry>(apply).await?.statements);
        plan.statements
            .extend(self.model_plan::<View>(apply).await?.statements);
        Ok(plan)
    }

    async fn transaction<T>(
        &self,
        work: impl AsyncFnOnce(&Transaction) -> orm::Result<T>,
    ) -> orm::Result<T> {
        match &self.schema {
            Some(scope) => scope.transaction(work).await,
            None => self.db.transaction(work).await,
        }
    }

    pub(super) fn stream<'a>(&'a self, name: &'a str) -> Result<Stream<'a>> {
        if !valid(name) {
            return Err(Error::Invalid("nome de fluxo inválido"));
        }
        Ok(Stream {
            store: self,
            name,
            id: key(self.tenant(), name),
        })
    }
}

fn at_revision<'a, M: Model>(db: &'a dyn Executor, id: &str, expected: i64) -> Query<'a, M> {
    Query::new(db).filter("id", id).filter("revision", expected)
}

/// Criação protegida pela chave primária. O savepoint permite verificar se
/// outro escritor venceu a disputa sem invalidar a sessão no PostgreSQL.
/// Depois da primeira versão, a comparação ocorre no próprio UPDATE.
async fn compare_and_set<M: Model>(
    tx: &Transaction,
    row: &M,
    id: &str,
    expected: i64,
    changes: &[(&str, Value)],
) -> orm::Result<bool> {
    if expected == 0 {
        let result = tx
            .savepoint(async |nested| nested.model::<M>().create(row).await)
            .await;
        if let Err(error) = result {
            if tx.model::<M>().get(id).await?.is_some() {
                return Ok(false);
            }
            return Err(error);
        }
        return Ok(true);
    }
    match at_revision::<M>(tx, id, expected).updates(changes).await? {
        1 => Ok(true),
        0 => Ok(false),
        _ => Err(orm::Error::Decode),
    }
}

pub(super) struct Stream<'a> {
    store: &'a EventStore,
    name: &'a str,
    id: String,
}

impl Stream<'_> {
    fn query<M: Model>(&self) -> Query<'_, M> {
        let executor: &dyn Executor = match &self.store.schema {
            Some(schema) => schema,
            None => &self.store.db,
        };
        Query::new(executor)
            .filter("tenant_id", self.store.tenant())
            .filter("stream_name", self.name)
    }

    pub(super) async fn head(&self) -> Result<i64> {
        match self.query::<Head>().get(&self.id).await? {
            Some(head) if head.revision > 0 => Ok(head.revision),
            None => Ok(0),
            _ => Err(Error::Inconsistent),
        }
    }

    pub(super) fn event_id(&self, version: i64) -> String {
        format!("{}-{version}", self.id)
    }

    pub(super) async fn write<E: Serialize + DeserializeOwned>(
        &self,
        expected: i64,
        next: i64,
        events: &[E],
        work: impl AsyncFnOnce(&Transaction) -> orm::Result<()>,
    ) -> Result<()> {
        let recorded_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Invalid("relógio anterior à época Unix"))?
            .as_millis() as i64;
        let head = Head {
            id: self.id.clone(),
            tenant_id: self.store.tenant().into(),
            stream_name: self.name.into(),
            revision: next,
        };
        let mut entries = Vec::with_capacity(events.len());
        for (offset, event) in events.iter().enumerate() {
            let revision = expected + 1 + offset as i64;
            entries.push(Entry {
                id: self.event_id(revision),
                tenant_id: head.tenant_id.clone(),
                stream_name: head.stream_name.clone(),
                revision,
                recorded_ms,
                payload: encode(event, self.store.db.dialect())?,
            });
        }

        let committed = self
            .store
            .transaction(async move |tx| {
                if !compare_and_set(tx, &head, &head.id, expected, &[("revision", next.into())])
                    .await?
                {
                    return Ok(false);
                }
                tx.model::<Entry>()
                    .create_in_batches(&entries, PAGE_SIZE)
                    .await?;
                work(tx).await?;
                Ok(true)
            })
            .await?;
        if !committed {
            return Err(Error::Conflict {
                expected,
                actual: self.head().await?,
            });
        }
        Ok(())
    }

    /// O IN carrega no máximo PAGE_SIZE chaves exatas. Uma lacuna não pode
    /// passar despercebida ao aplicar o estado de versões posteriores.
    pub(super) async fn page<E: DeserializeOwned>(
        &self,
        after: i64,
        end: i64,
    ) -> Result<Vec<Record<E>>> {
        let ids = (after + 1..=end).map(|v| self.event_id(v));
        let rows = self
            .query::<Entry>()
            .filter_in("id", ids)
            .order_by("revision")
            .find()
            .await?;
        if rows.len() as i64 != end - after {
            return Err(Error::Inconsistent);
        }
        rows.into_iter()
            .enumerate()
            .map(|(offset, row)| {
                let version = after + offset as i64 + 1;
                if row.revision != version || row.id != self.event_id(version) {
                    return Err(Error::Inconsistent);
                }
                Ok(Record {
                    id: row.id,
                    version,
                    recorded_ms: row.recorded_ms,
                    event: decode(row.payload)?,
                })
            })
            .collect()
    }

    pub(super) async fn replay<T, E: DeserializeOwned>(
        &self,
        data: &mut Versioned<T>,
        end: i64,
        apply: impl Fn(&mut T, &Record<E>) -> Result<()>,
    ) -> Result<()> {
        while data.version < end {
            let upper = end.min(data.version.saturating_add(PAGE_SIZE as i64));
            for record in self.page(data.version, upper).await? {
                apply(&mut data.state, &record)?;
                data.version = record.version;
            }
        }
        Ok(())
    }

    fn view_id<P: Projection>(&self) -> Result<String> {
        if !valid(P::NAME) {
            return Err(Error::Invalid("nome de projeção inválido"));
        }
        Ok(key(&self.id, P::NAME))
    }

    pub(super) async fn view<P: Projection>(&self) -> Result<Option<View>> {
        let row = self
            .query::<View>()
            .filter("view_name", P::NAME)
            .get(self.view_id::<P>()?)
            .await?;
        if row.as_ref().is_some_and(|v| v.revision <= 0) {
            return Err(Error::Inconsistent);
        }
        Ok(row)
    }

    pub(super) async fn publish<P: Projection>(
        &self,
        expected: i64,
        data: &Versioned<P>,
    ) -> Result<()> {
        let view = View {
            id: self.view_id::<P>()?,
            tenant_id: self.store.tenant().into(),
            stream_name: self.name.into(),
            view_name: P::NAME.into(),
            revision: data.version,
            payload: encode(&data.state, self.store.db.dialect())?,
        };
        let changes = [
            ("revision", view.revision.into()),
            ("payload", (&view.payload).into()),
        ];
        let saved = self
            .store
            .transaction(async |tx| compare_and_set(tx, &view, &view.id, expected, &changes).await)
            .await?;
        if !saved {
            return Err(Error::ProjectionConflict);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_distinguish_scopes() {
        assert_ne!(key("a", "bc"), key("ab", "c"));
        assert_ne!(key("a", "b"), key("A", "b"));
    }

    #[test]
    fn scalar_event_and_oracle_json_boundary() {
        let data = encode(&42i64, Dialect::Oracle).unwrap();
        assert_eq!(data, serde_json::json!({"data":42}));
        assert_eq!(decode::<i64>(data).unwrap(), 42);
        let overhead = encode(&String::new(), Dialect::Oracle)
            .unwrap()
            .to_string()
            .len();
        let value = "a".repeat(4000 - overhead);
        assert!(encode(&value, Dialect::Oracle).is_ok());
        assert!(encode(&(value.clone() + "b"), Dialect::Oracle).is_err());
        assert!(encode(&(value + "b"), Dialect::Postgres).is_ok());
        assert!(encode(&f64::NAN, Dialect::Postgres).is_err());
    }

    struct Render(Dialect);
    #[async_trait::async_trait]
    impl Executor for Render {
        fn dialect(&self) -> Dialect {
            self.0
        }
        fn schema_name(&self) -> Option<&str> {
            Some("loja")
        }
        async fn run(&self, _: orm::Statement) -> orm::Result<orm::Outcome> {
            unreachable!("teste sem driver")
        }
    }

    #[test]
    fn postgres_and_oracle_bind_revision_and_event_values() -> Result<()> {
        for (dialect, prefix) in [(Dialect::Postgres, "$"), (Dialect::Oracle, ":")] {
            let db = Render(dialect);
            let head =
                at_revision::<Head>(&db, "private", 7).update_sql(&[("revision", 8i64.into())])?;
            assert_eq!(
                head.sql,
                format!(
                    "UPDATE loja.arara_streams SET revision = {prefix}1 WHERE id = {prefix}2 AND revision = {prefix}3"
                )
            );
            assert_eq!(head.params, [8i64.into(), "private".into(), 7i64.into()]);
            let item = Entry {
                id: "private-8".into(),
                tenant_id: "acme".into(),
                stream_name: "invoice".into(),
                revision: 8,
                recorded_ms: 42,
                payload: encode(&true, dialect)?,
            };
            let insert = Query::<Entry>::new(&db).insert_sql(&item)?;
            assert!(insert.sql.starts_with("INSERT INTO loja.arara_events (id, tenant_id, stream_name, revision, recorded_ms, payload)"));
            assert!(insert.sql.ends_with(&format!("{prefix}6)")));
            assert_eq!(insert.params, item.values());
            let view = at_revision::<View>(&db, "view-id", 7)
                .update_sql(&[("revision", 8i64.into()), ("payload", item.payload.into())])?;
            assert_eq!(
                view.sql,
                format!(
                    "UPDATE loja.arara_views SET revision = {prefix}1, payload = {prefix}2 WHERE id = {prefix}3 AND revision = {prefix}4"
                )
            );
        }
        Ok(())
    }
}
