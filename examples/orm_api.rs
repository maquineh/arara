//! API local de demonstração. Consulte docs/api-orm.md antes de migrar um esquema.
#[cfg(not(any(feature = "postgres", feature = "oracle")))]
fn main() -> Result<(), &'static str> {
    Err("adicione a feature postgres ou oracle à feature orm")
}

#[cfg(any(feature = "postgres", feature = "oracle"))]
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    estoque::run().await
}

#[cfg(any(feature = "postgres", feature = "oracle"))]
pub mod estoque {
    use arara::{
        App, IntoResponse, Json, Path, Query,
        axum::{Extension, http::StatusCode, response::Response},
        db::DbError,
        orm::{
            Database, Dialect, Error, Executor, Model,
            migration::{Migration, Migrator, State},
        },
    };
    use serde::{Deserialize, Serialize};
    use serde_json::json;
    use std::env;

    // Listas de SQL específicas do banco. A criação e a reversão são explícitas.
    const PG_CAT: &[&str] = &["CREATE TABLE arara_api_categorias (
        id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
        nome VARCHAR(80) UNIQUE NOT NULL)"];
    const PG_PROD: &[&str] = &[
        "CREATE TABLE arara_api_produtos (
            id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
            nome VARCHAR(120) NOT NULL,
            categoria_id BIGINT NOT NULL REFERENCES arara_api_categorias(id),
            preco_centavos BIGINT NOT NULL CHECK (preco_centavos >= 0),
            estoque BIGINT NOT NULL CHECK (estoque >= 0))",
        "CREATE INDEX arara_api_prod_cat ON arara_api_produtos(categoria_id)",
    ];
    const PG_MOV: &[&str] = &["CREATE TABLE arara_api_movimentos (
        id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
        produto_id BIGINT NOT NULL REFERENCES arara_api_produtos(id),
        referencia VARCHAR(80) NOT NULL,
        delta BIGINT NOT NULL CHECK (delta <> 0),
        saldo BIGINT NOT NULL CHECK (saldo >= 0),
        UNIQUE (produto_id, referencia))"];
    const ORA_CAT: &[&str] = &["CREATE TABLE arara_api_categorias (
        id NUMBER(19) GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
        nome VARCHAR2(80 CHAR) NOT NULL UNIQUE)"];
    const ORA_PROD: &[&str] = &[
        "CREATE TABLE arara_api_produtos (
            id NUMBER(19) GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
            nome VARCHAR2(120 CHAR) NOT NULL,
            categoria_id NUMBER(19) NOT NULL REFERENCES arara_api_categorias(id),
            preco_centavos NUMBER(19) NOT NULL CHECK (preco_centavos >= 0),
            estoque NUMBER(19) NOT NULL CHECK (estoque >= 0))",
        "CREATE INDEX arara_api_prod_cat ON arara_api_produtos(categoria_id)",
    ];
    const ORA_MOV: &[&str] = &["CREATE TABLE arara_api_movimentos (
        id NUMBER(19) GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
        produto_id NUMBER(19) NOT NULL REFERENCES arara_api_produtos(id),
        referencia VARCHAR2(80 CHAR) NOT NULL,
        delta NUMBER(19) NOT NULL CHECK (delta <> 0),
        saldo NUMBER(19) NOT NULL CHECK (saldo >= 0),
        UNIQUE (produto_id, referencia))"];

    pub fn plan(dialect: Dialect) -> [Migration<'static>; 3] {
        let (cat, prod, mov) = match dialect {
            Dialect::Postgres => (PG_CAT, PG_PROD, PG_MOV),
            Dialect::Oracle => (ORA_CAT, ORA_PROD, ORA_MOV),
        };
        [
            Migration::new(
                201,
                "api_categorias",
                cat,
                &["DROP TABLE arara_api_categorias"],
            ),
            Migration::new(
                202,
                "api_produtos",
                prod,
                &["DROP TABLE arara_api_produtos"],
            ),
            Migration::new(
                203,
                "api_movimentos",
                mov,
                &["DROP TABLE arara_api_movimentos"],
            ),
        ]
    }

    #[derive(Clone, Serialize, Model)]
    #[arara(table = "arara_api_categorias", crate_path = "arara::orm")]
    struct Categoria {
        #[arara(generated)]
        id: i64,
        nome: String,
    }

    #[derive(Clone, Serialize, Model)]
    #[arara(table = "arara_api_produtos", crate_path = "arara::orm")]
    struct Produto {
        #[arara(generated)]
        id: i64,
        nome: String,
        categoria_id: i64,
        preco_centavos: i64,
        estoque: i64,
        #[arara(skip)]
        #[serde(skip_serializing_if = "Option::is_none")]
        categoria: Option<Categoria>,
    }

    #[derive(Clone, Serialize, Model)]
    #[arara(table = "arara_api_movimentos", crate_path = "arara::orm")]
    struct Movimento {
        #[arara(generated)]
        id: i64,
        produto_id: i64,
        referencia: String,
        delta: i64,
        saldo: i64,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct DadosCategoria {
        nome: String,
    }

    // O saldo inicial é zero. Somente a rota de movimentos altera o estoque.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct DadosProduto {
        nome: String,
        categoria_id: i64,
        preco_centavos: i64,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct DadosMovimento {
        referencia: String,
        delta: i64,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Pagina {
        limite: Option<u32>,
        inicio: Option<u32>,
    }

    impl Pagina {
        fn limites(&self) -> Api<(u32, u32)> {
            let n = self.limite.unwrap_or(25);
            if !(1..=100).contains(&n) {
                return Err(Falha::Entrada);
            }
            Ok((n, self.inicio.unwrap_or(0)))
        }
    }

    enum Falha {
        Entrada,
        Ausente,
        Conflito,
        Banco,
    }
    type Api<T> = Result<T, Falha>;

    impl From<Error> for Falha {
        fn from(err: Error) -> Self {
            match err {
                Error::NotFound => Self::Ausente,
                #[cfg(feature = "postgres")]
                Error::Db(DbError::Postgres {
                    sqlstate: Some(code),
                }) if matches!(code.as_str(), "23503" | "23505") => Self::Conflito,
                #[cfg(feature = "oracle")]
                Error::Db(DbError::Oracle {
                    oci: Some(1 | 2291 | 2292),
                    ..
                }) => Self::Conflito,
                _ => Self::Banco,
            }
        }
    }

    impl IntoResponse for Falha {
        fn into_response(self) -> Response {
            let (code, msg) = match self {
                Self::Entrada => (StatusCode::UNPROCESSABLE_ENTITY, "dados inválidos"),
                Self::Ausente => (StatusCode::NOT_FOUND, "registro não encontrado"),
                Self::Conflito => (
                    StatusCode::CONFLICT,
                    "conflito de integridade ou saldo insuficiente",
                ),
                Self::Banco => (StatusCode::INTERNAL_SERVER_ERROR, "falha de persistência"),
            };
            (code, Json(json!({"erro":msg}))).into_response()
        }
    }

    fn texto(raw: &str, max: usize) -> Api<String> {
        let value = raw.trim();
        if value.is_empty() || value.chars().count() > max || value.contains('\0') {
            return Err(Falha::Entrada);
        }
        Ok(value.to_owned())
    }

    fn uma_linha(affected: u64) -> Api<()> {
        match affected {
            1 => Ok(()),
            0 => Err(Falha::Ausente),
            _ => Err(Falha::Banco),
        }
    }

    async fn categorias(
        Extension(db): Extension<Database>,
        Query(page): Query<Pagina>,
    ) -> Api<Json<Vec<Categoria>>> {
        let (n, offset) = page.limites()?;
        Ok(Json(
            db.model::<Categoria>()
                .order_by("id")
                .limit(n.into())
                .offset(offset.into())
                .find()
                .await?,
        ))
    }

    async fn categoria(
        Extension(db): Extension<Database>,
        Path(id): Path<i64>,
    ) -> Api<Json<Categoria>> {
        Ok(Json(
            db.model::<Categoria>()
                .get(id)
                .await?
                .ok_or(Falha::Ausente)?,
        ))
    }

    async fn criar_categoria(
        Extension(db): Extension<Database>,
        Json(data): Json<DadosCategoria>,
    ) -> Api<(StatusCode, Json<Categoria>)> {
        let model = Categoria {
            id: 0,
            nome: texto(&data.nome, 80)?,
        };
        Ok((
            StatusCode::CREATED,
            Json(db.model::<Categoria>().create(&model).await?),
        ))
    }

    async fn editar_categoria(
        Extension(db): Extension<Database>,
        Path(id): Path<i64>,
        Json(data): Json<DadosCategoria>,
    ) -> Api<Json<Categoria>> {
        let model = Categoria {
            id,
            nome: texto(&data.nome, 80)?,
        };
        uma_linha(db.model::<Categoria>().save(&model).await?)?;
        Ok(Json(model))
    }

    async fn remover_categoria(
        Extension(db): Extension<Database>,
        Path(id): Path<i64>,
    ) -> Api<StatusCode> {
        uma_linha(db.model::<Categoria>().filter("id", id).delete().await?)?;
        Ok(StatusCode::NO_CONTENT)
    }

    // Uma consulta dos produtos e uma para todas as suas categorias na página.
    async fn produtos(
        Extension(db): Extension<Database>,
        Query(page): Query<Pagina>,
    ) -> Api<Json<Vec<Produto>>> {
        let (n, offset) = page.limites()?;
        let rows = db
            .model::<Produto>()
            .preload_belongs_to::<Categoria>("categoria_id", |p, c| p.categoria = c)
            .order_by("id")
            .limit(n.into())
            .offset(offset.into())
            .find()
            .await?;
        Ok(Json(rows))
    }

    async fn produto(
        Extension(db): Extension<Database>,
        Path(id): Path<i64>,
    ) -> Api<Json<Produto>> {
        let row = db
            .model::<Produto>()
            .preload_belongs_to::<Categoria>("categoria_id", |p, c| p.categoria = c)
            .get(id)
            .await?
            .ok_or(Falha::Ausente)?;
        Ok(Json(row))
    }

    impl DadosProduto {
        fn model(self, id: i64, estoque: i64) -> Api<Produto> {
            if self.categoria_id <= 0 || self.preco_centavos < 0 {
                return Err(Falha::Entrada);
            }
            Ok(Produto {
                id,
                nome: texto(&self.nome, 120)?,
                categoria_id: self.categoria_id,
                preco_centavos: self.preco_centavos,
                estoque,
                categoria: None,
            })
        }
    }

    async fn criar_produto(
        Extension(db): Extension<Database>,
        Json(data): Json<DadosProduto>,
    ) -> Api<(StatusCode, Json<Produto>)> {
        let model = data.model(0, 0)?;
        Ok((
            StatusCode::CREATED,
            Json(db.model::<Produto>().create(&model).await?),
        ))
    }

    async fn editar_produto(
        Extension(db): Extension<Database>,
        Path(id): Path<i64>,
        Json(data): Json<DadosProduto>,
    ) -> Api<Json<Produto>> {
        let mut model = data.model(id, 0)?;
        let tx = db.begin().await?;
        // O bloqueio impede que uma edição restaure um saldo antigo.
        model.estoque = tx
            .model::<Produto>()
            .for_update()
            .get(id)
            .await?
            .ok_or(Falha::Ausente)?
            .estoque;
        uma_linha(tx.model::<Produto>().save(&model).await?)?;
        tx.commit().await?;
        Ok(Json(model))
    }

    async fn remover_produto(
        Extension(db): Extension<Database>,
        Path(id): Path<i64>,
    ) -> Api<StatusCode> {
        uma_linha(db.model::<Produto>().filter("id", id).delete().await?)?;
        Ok(StatusCode::NO_CONTENT)
    }

    async fn movimentar(
        Extension(db): Extension<Database>,
        Path(id): Path<i64>,
        Json(data): Json<DadosMovimento>,
    ) -> Api<(StatusCode, Json<Movimento>)> {
        let referencia = texto(&data.referencia, 80)?;
        if data.delta == 0 {
            return Err(Falha::Entrada);
        }
        let tx = db.begin().await?;
        let mut p = tx
            .model::<Produto>()
            .for_update()
            .get(id)
            .await?
            .ok_or(Falha::Ausente)?;
        p.estoque = p.estoque.checked_add(data.delta).ok_or(Falha::Entrada)?;
        if p.estoque < 0 {
            tx.rollback().await?;
            return Err(Falha::Conflito);
        }
        uma_linha(tx.model::<Produto>().save(&p).await?)?;
        let movement = Movimento {
            id: 0,
            produto_id: id,
            referencia,
            delta: data.delta,
            saldo: p.estoque,
        };
        // Se a referência já existir, a falha no INSERT desfaz a mudança do saldo.
        let saved = tx.model::<Movimento>().create(&movement).await?;
        tx.commit().await?;
        Ok((StatusCode::CREATED, Json(saved)))
    }

    async fn movimentos(
        Extension(db): Extension<Database>,
        Path(id): Path<i64>,
        Query(page): Query<Pagina>,
    ) -> Api<Json<Vec<Movimento>>> {
        let (n, offset) = page.limites()?;
        if db.model::<Produto>().get(id).await?.is_none() {
            return Err(Falha::Ausente);
        }
        Ok(Json(
            db.model::<Movimento>()
                .filter("produto_id", id)
                .order_by("id")
                .limit(n.into())
                .offset(offset.into())
                .find()
                .await?,
        ))
    }

    pub fn app(db: Database) -> App {
        App::new()
            .orm(db)
            .get("/categorias", categorias)
            .post("/categorias", criar_categoria)
            .get("/categorias/:id", categoria)
            .put("/categorias/:id", editar_categoria)
            .delete("/categorias/:id", remover_categoria)
            .get("/produtos", produtos)
            .post("/produtos", criar_produto)
            .get("/produtos/:id", produto)
            .put("/produtos/:id", editar_produto)
            .delete("/produtos/:id", remover_produto)
            .get("/produtos/:id/movimentos", movimentos)
            .post("/produtos/:id/movimentos", movimentar)
    }

    pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
        let cmd = env::args().nth(1).ok_or("use up, status, serve ou down")?;
        let db = match env::var("ARARA_ORM_BACKEND").as_deref() {
            #[cfg(feature = "postgres")]
            Ok("postgres") => Database::from_postgres(arara::db::Postgres::from_env().await?),
            #[cfg(feature = "oracle")]
            Ok("oracle") => Database::from_oracle(arara::db::Oracle::from_env().await?),
            _ => {
                return Err(
                    "defina ARARA_ORM_BACKEND e habilite a feature postgres ou oracle".into(),
                );
            }
        };
        let plan = plan(db.dialect());
        let migrator = Migrator::new(&plan)?.with_history("arara_api_migrations")?;
        match cmd.as_str() {
            "up" => println!("Versões aplicadas {:?}", migrator.up(&db).await?),
            "status" => {
                for item in migrator.status(&db).await? {
                    println!("{} {} {:?}", item.version, item.name, item.state);
                }
            }
            "down" => println!("Versões revertidas {:?}", migrator.down(&db, 1).await?),
            "serve" => {
                if migrator
                    .status(&db)
                    .await?
                    .iter()
                    .any(|item| !matches!(item.state, State::Applied))
                {
                    return Err("há migrations pendentes ou incompletas".into());
                }
                println!("API local em http://127.0.0.1:3103");
                app(db).run("127.0.0.1:3103").await?;
            }
            _ => return Err("use up, status, serve ou down".into()),
        }
        Ok(())
    }
}
