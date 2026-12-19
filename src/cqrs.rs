//! CQRS por fluxo. [Aggregate] decide os fatos que [EventStore::execute] grava.
//! [Projection] mantém um modelo de leitura independente, reconstruível a partir
//! do histórico. Cada gravação exige a versão observada pelo chamador.
//! Consulte `docs/cqrs.md` e `examples/cqrs.rs`.

mod storage;

use crate::orm::{self, Database, Schema, Transaction};
use serde::{Serialize, de::DeserializeOwned};
use std::{collections::BTreeMap, sync::Arc};

/// Número máximo de eventos por comando, append e página de leitura.
pub const PAGE_SIZE: usize = 128;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Database(#[from] orm::Error),
    #[error("versão esperada {expected}, versão atual {actual}")]
    Conflict { expected: i64, actual: i64 },
    #[error("a projeção mudou durante o processamento")]
    ProjectionConflict,
    #[error("comando rejeitado: {0}")]
    Rejected(&'static str),
    #[error("argumento inválido: {0}")]
    Invalid(&'static str),
    #[error("sequência de eventos ou checkpoint inconsistente")]
    Inconsistent,
    #[error("não foi possível serializar ou interpretar o registro")]
    Codec,
}

pub type Result<T> = std::result::Result<T, Error>;

/// Estado reconstruído até a versão indicada, inclusive.
#[derive(Debug, Default, Serialize, PartialEq, Eq)]
pub struct Versioned<T> {
    pub version: i64,
    pub state: T,
}

/// Uma posição imutável no fluxo. A ordem depende de `version`, não do relógio.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Record<E> {
    pub id: String,
    pub version: i64,
    pub recorded_ms: i64,
    pub event: E,
}

/// Lado da escrita. `decide` não deve produzir efeitos externos. `apply` é
/// chamado tanto para fatos novos quanto para fatos lidos durante o replay.
pub trait Aggregate: Default {
    type Command;
    type Event: Serialize + DeserializeOwned;

    fn decide(&self, command: Self::Command) -> Result<Vec<Self::Event>>;
    fn apply(&mut self, event: &Self::Event) -> Result<()>;
}

/// Lado da leitura. Dê nomes distintos a projeções diferentes do mesmo fluxo.
/// `update` deve ser determinístico, pois o replay pode repeti-lo.
pub trait Projection: Default + Serialize + DeserializeOwned {
    const NAME: &'static str;
    type Event: DeserializeOwned;

    fn update(&mut self, record: &Record<Self::Event>) -> Result<()>;
}

/// Registro injetável dos tenants configurados. Autorize o tenant antes de chamar [Self::get].
#[derive(Clone)]
pub struct EventStores(Arc<BTreeMap<String, EventStore>>);

impl EventStores {
    pub fn new(stores: Vec<EventStore>) -> orm::Result<Self> {
        if stores.is_empty() {
            return Err(orm::Error::Invalid("nenhum event store configurado"));
        }
        let mut map = BTreeMap::new();
        for store in stores {
            if map.insert(store.tenant().to_owned(), store).is_some() {
                return Err(orm::Error::Invalid("tenant repetido no event store"));
            }
        }
        Ok(Self(Arc::new(map)))
    }

    pub fn get(&self, tenant: &str) -> Option<&EventStore> {
        self.0.get(tenant)
    }
}

/// Histórico e projeções restritos ao tenant e schema autorizados.
#[derive(Clone)]
pub struct EventStore {
    db: Database,
    schema: Option<Schema>,
    tenant: Arc<str>,
}

fn valid(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn next_version(expected: i64, count: usize) -> Result<i64> {
    if expected < 0 || !(1..=PAGE_SIZE).contains(&count) {
        return Err(Error::Invalid("versão negativa ou lote fora de 1 a 128"));
    }
    expected
        .checked_add(count as i64)
        .ok_or(Error::Invalid("versão fora do limite"))
}

impl EventStore {
    /// Selecione apenas um tenant e um schema previamente autorizados.
    pub fn new(db: Database, tenant: &str, schema: Option<&str>) -> orm::Result<Self> {
        if !valid(tenant) {
            return Err(orm::Error::Invalid("tenant inválido no event store"));
        }
        let schema = schema.map(|s| db.schema(s)).transpose()?;
        Ok(Self {
            db,
            schema,
            tenant: tenant.into(),
        })
    }

    pub fn tenant(&self) -> &str {
        &self.tenant
    }

    /// Versão zero significa que o fluxo ainda não existe.
    pub async fn version(&self, stream: &str) -> Result<i64> {
        self.stream(stream)?.head().await
    }

    /// ID determinístico de uma posição, compatível com o barramento persistente.
    /// Não consulta o banco. Útil em [Self::execute_with] para registrar a Outbox.
    pub fn event_id(&self, stream: &str, version: i64) -> Result<String> {
        if version < 1 {
            return Err(Error::Invalid("a primeira versão do evento é 1"));
        }
        Ok(self.stream(stream)?.event_id(version))
    }

    /// Lê até `limit` eventos após `after`, em ordem crescente de versão.
    pub async fn read<E: DeserializeOwned>(
        &self,
        stream: &str,
        after: i64,
        limit: usize,
    ) -> Result<Vec<Record<E>>> {
        if after < 0 || !(1..=PAGE_SIZE).contains(&limit) {
            return Err(Error::Invalid("cursor negativo ou página fora de 1 a 128"));
        }
        let stream = self.stream(stream)?;
        let end = stream.head().await?.min(after.saturating_add(limit as i64));
        if after >= end {
            return Ok(vec![]);
        }
        stream.page(after, end).await
    }

    /// Confirma todo o lote em uma transação. O retorno é a última versão gravada.
    pub async fn append<E: Serialize + DeserializeOwned>(
        &self,
        stream: &str,
        expected: i64,
        events: &[E],
    ) -> Result<i64> {
        self.append_with(stream, expected, events, async |_| Ok(()))
            .await
    }

    /// Permite, por exemplo, incluir uma mensagem na Outbox na mesma transação.
    /// Use o handle fornecido exclusivamente para SQL transacional. Não publique
    /// em um broker nem faça chamadas externas dentro do callback.
    pub async fn append_with<E: Serialize + DeserializeOwned>(
        &self,
        stream: &str,
        expected: i64,
        events: &[E],
        work: impl AsyncFnOnce(&Transaction) -> orm::Result<()>,
    ) -> Result<i64> {
        let next = next_version(expected, events.len())?;
        self.stream(stream)?
            .write(expected, next, events, work)
            .await?;
        Ok(next)
    }

    /// Reconstitui o agregado a partir do estado inicial e do histórico confirmado.
    pub async fn load<A: Aggregate>(&self, stream: &str) -> Result<Versioned<A>> {
        let stream = self.stream(stream)?;
        let end = stream.head().await?;
        let mut data = Versioned::<A>::default();
        stream
            .replay(&mut data, end, |a, record| a.apply(&record.event))
            .await?;
        Ok(data)
    }

    /// Valida a versão, decide e aplica os eventos, depois confirma a gravação
    /// com nova conferência da versão no banco.
    pub async fn execute<A: Aggregate>(
        &self,
        stream: &str,
        expected: i64,
        command: A::Command,
    ) -> Result<Versioned<A>> {
        self.execute_with::<A>(stream, expected, command, async |_, _| Ok(()))
            .await
    }

    /// Executa a escrita adicional no mesmo commit do comando. O callback
    /// recebe os eventos decididos pelo agregado, na ordem de gravação.
    pub async fn execute_with<A: Aggregate>(
        &self,
        stream: &str,
        expected: i64,
        command: A::Command,
        work: impl AsyncFnOnce(&Transaction, &[A::Event]) -> orm::Result<()>,
    ) -> Result<Versioned<A>> {
        if expected < 0 {
            return Err(Error::Invalid("versão negativa"));
        }
        let stream = self.stream(stream)?;
        let actual = stream.head().await?;
        if actual != expected {
            return Err(Error::Conflict { expected, actual });
        }
        let mut data = Versioned::<A>::default();
        stream
            .replay(&mut data, actual, |a, record| a.apply(&record.event))
            .await?;
        let events = data.state.decide(command)?;
        let next = next_version(expected, events.len())?;
        for event in &events {
            data.state.apply(event)?;
        }
        let events = &events[..];
        stream
            .write(expected, next, events, async move |tx| {
                work(tx, events).await
            })
            .await?;
        data.version = next;
        Ok(data)
    }

    /// Consulta apenas o modelo de leitura materializado. Retorna `None` se ainda
    /// não houver projeção. O checkpoint pode estar atrás de [Self::version].
    pub async fn query<P: Projection>(&self, stream: &str) -> Result<Option<Versioned<P>>> {
        self.stream(stream)?
            .view::<P>()
            .await?
            .map(|row| row.decode())
            .transpose()
    }

    /// Avança uma projeção a partir do checkpoint salvo.
    pub async fn project<P: Projection>(&self, stream: &str) -> Result<Versioned<P>> {
        self.refresh(stream, false).await
    }

    /// Recalcula uma projeção desde a versão zero sem apagar o modelo anterior
    /// até a confirmação. Útil para corrigir um modelo de leitura.
    pub async fn rebuild<P: Projection>(&self, stream: &str) -> Result<Versioned<P>> {
        self.refresh(stream, true).await
    }

    async fn refresh<P: Projection>(&self, stream: &str, rebuild: bool) -> Result<Versioned<P>> {
        let stream = self.stream(stream)?;
        // Primeiro o checkpoint e só depois o limite. Um novo append durante
        // o replay fica para a próxima rodada. As páginas já lidas são imutáveis.
        let old = stream.view::<P>().await?;
        let expected = old.as_ref().map_or(0, |v| v.revision);
        let end = stream.head().await?;
        if expected > end {
            return Err(Error::Inconsistent);
        }
        let mut data = match old {
            Some(row) if !rebuild => row.decode()?,
            _ => Versioned::<P>::default(),
        };
        if data.version < end {
            stream.replay(&mut data, end, P::update).await?;
            stream.publish(expected, &data).await?;
        }
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_limits_before_writing() {
        assert_eq!(next_version(0, 128).unwrap(), 128);
        assert_eq!(next_version(i64::MAX - 1, 1).unwrap(), i64::MAX);
        for (v, n) in [(-1, 1), (0, 0), (1, 129), (i64::MAX, 1)] {
            assert!(matches!(next_version(v, n), Err(Error::Invalid(_))));
        }
    }

    #[test]
    fn tenant_stream_and_projection_use_bounded_names() {
        for invalid in ["", "a:b", "loja/1", "á", "a b", &"x".repeat(129)] {
            assert!(!valid(invalid));
        }
        assert!(valid("produto.v2-42_TEST"));
    }
}
