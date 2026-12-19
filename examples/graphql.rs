//! Exemplo em memória. Execute e faça POST em http://127.0.0.1:3109/graphql.
use arara::{
    App,
    graphql::{self, async_graphql},
};
use std::sync::{
    Arc,
    atomic::{AtomicI32, Ordering},
};

struct Query(Arc<AtomicI32>);

#[async_graphql::Object(crate = "arara::graphql::async_graphql")]
impl Query {
    async fn estoque(&self) -> i32 {
        self.0.load(Ordering::SeqCst)
    }
}

struct Mutation(Arc<AtomicI32>);

#[async_graphql::Object(crate = "arara::graphql::async_graphql")]
impl Mutation {
    async fn reservar(&self, quantidade: i32) -> async_graphql::Result<i32> {
        if quantidade <= 0 {
            return Err("informe uma quantidade positiva".into());
        }
        self.0
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |saldo| {
                (saldo >= quantidade).then(|| saldo - quantidade)
            })
            .map(|anterior| anterior - quantidade)
            .map_err(|_| "estoque insuficiente".into())
    }
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let saldo = Arc::new(AtomicI32::new(20));
    let api = graphql::endpoint(Query(saldo.clone()), Mutation(saldo));
    println!("GraphQL em http://127.0.0.1:3109/graphql");
    App::new().merge(api.router()).run("127.0.0.1:3109").await
}
