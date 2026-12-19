# Estoque com Arara e Arara ORM

[English](../api-orm.md) · **Português (Brasil)** · [Todos os guias](README.md)

O [exemplo de API](../../examples/orm_api.rs) demonstra CRUD de categorias e produtos, carregamento das categorias em lote e uma movimentação de estoque com duas escritas na mesma transação. A API escuta em `127.0.0.1:3103`, sem autenticação. Use apenas um banco de desenvolvimento e mantenha a porta local.

## Executar

Escolha um banco e configure as [variáveis do pool](bancos.md) em um esquema exclusivo. O usuário do exemplo precisa de permissão para criar tabelas, chaves estrangeiras, colunas de identidade e índices. A configuração não lê arquivos `.env` automaticamente.

| Destino | Seleção no shell | Variáveis de conexão |
| --- | --- | --- |
| PostgreSQL | `export ARARA_ORM_BACKEND=postgres` | `ARARA_POSTGRES_URL` e, se necessário, `ARARA_POSTGRES_CA` |
| Oracle | `export ARARA_ORM_BACKEND=oracle` | `ARARA_ORACLE_USER`, `ARARA_ORACLE_PASSWORD`, `ARARA_ORACLE_DSN` e Oracle Client instalado |

Execute a partir da raiz do projeto com Bash. A feature `orm` inclui os modelos e o atalho de integração. A segunda feature seleciona o driver.

```sh
cargo run --locked --no-default-features --features "orm,$ARARA_ORM_BACKEND" --example orm_api -- status
cargo run --locked --no-default-features --features "orm,$ARARA_ORM_BACKEND" --example orm_api -- up
cargo run --locked --no-default-features --features "orm,$ARARA_ORM_BACKEND" --example orm_api -- serve
```

O comando `status` confere o histórico e pode inicializar a tabela `arara_api_migrations`. O comando `up` instala apenas as versões pendentes. A versão 201 cria `arara_api_categorias`, a 202 cria `arara_api_produtos` e seu índice, e a 203 cria `arara_api_movimentos`. O servidor exige as três versões aplicadas. A inicialização de `serve` verifica o histórico e deixa as tabelas de negócio inalteradas.

**Reversão de esquema apaga dados.** O comando `down` remove a última versão aplicada, incluindo a tabela correspondente. Antes de usá-lo, pare o servidor e confirme o banco de destino. DDL em Oracle tem commits implícitos. Consulte [o guia de migrations](migrations.md) antes de reparar uma versão interrompida.

## Experimentar as rotas

Em outro terminal, use os IDs retornados pelos dois primeiros POSTs. O roteiro a seguir utiliza `curl` e `jq` e pressupõe um esquema novo.

```sh
api=http://127.0.0.1:3103
categoria=$(curl -fsS "$api/categorias" -H 'Content-Type: application/json' \
  -d '{"nome":"Papelaria"}' | jq -er '.id')
produto=$(curl -fsS "$api/produtos" -H 'Content-Type: application/json' \
  -d "{\"nome\":\"Caderno\",\"categoria_id\":$categoria,\"preco_centavos\":1590}" | jq -er '.id')

curl -fsS "$api/produtos?limite=10&inicio=0" | jq
curl -i "$api/produtos/$produto/movimentos" -H 'Content-Type: application/json' \
  -d '{"referencia":"NF-001","delta":10}'
curl -i "$api/produtos/$produto/movimentos" -H 'Content-Type: application/json' \
  -d '{"referencia":"NF-001","delta":10}'
curl -fsS "$api/produtos/$produto" | jq
curl -fsS "$api/produtos/$produto/movimentos" | jq
```

A primeira entrada devolve HTTP 201 e saldo 10. A repetição devolve HTTP 409 porque a referência é única por produto. O saldo permanece 10 e o extrato contém uma única linha. Um débito usa `delta` negativo e uma nova referência.

| Método e caminho | Comportamento |
| --- | --- |
| GET e POST `/categorias` | Listam ou criam uma categoria com `nome` |
| GET, PUT e DELETE `/categorias/:id` | Consultam, renomeiam ou removem uma categoria livre de vínculos |
| GET e POST `/produtos` | Listam com categoria ou criam com `nome`, `categoria_id` e `preco_centavos` |
| GET, PUT e DELETE `/produtos/:id` | Consultam, substituem os dados cadastrais ou removem um produto sem movimentos |
| GET e POST `/produtos/:id/movimentos` | Consultam o extrato ou registram uma alteração com `referencia` e `delta` |

As listas aceitam `limite` de 1 a 100, com padrão 25, e `inicio` como deslocamento a partir de zero. A ordenação usa a chave primária. Dados de negócio inválidos geram 422 e registros ausentes geram 404. Conflitos de integridade e saldo insuficiente geram 409. A remoção bem-sucedida gera 204.

## Pontos de integração

- `App::new().orm(db)` injeta o pool compartilhado. Cada handler recebe `Extension<Database>` e acessa o ORM por `arara::orm`. O atributo `#[arara(crate_path = "arara::orm")]` direciona o código gerado pela macro para essa reexportação.
- `Produto.categoria` tem `#[arara(skip)]`. A listagem lê os produtos e depois carrega todas as categorias da página com `preload_belongs_to` em uma consulta adicional. Os resultados são associados na ordem original.
- O estoque começa em zero. O PUT do produto usa `FOR UPDATE` e preserva o saldo. O POST de movimentos bloqueia o mesmo registro, valida o saldo, faz o UPDATE e grava o lançamento antes do commit. A falha no segundo comando desfaz a primeira alteração.
- A integração não depende do login. Em uma aplicação com autenticação, proteja as rotas de escrita e defina autorização por usuário antes de expor a API.

## Testar com banco descartável

O [teste HTTP](../../tests/orm_api.rs) envia requisições ao roteador real, dentro do processo, com a conexão real do banco selecionado. Ele cria e reverte as três versões e deixa a tabela de histórico. A execução requer `ARARA_ORM_TEST=1`, um esquema temporário exclusivo e todas as versões pendentes. Se houver falha, descarte o esquema de teste antes de repetir.

```sh
ARARA_ORM_TEST=1 cargo test --locked --no-default-features --features orm,postgres --test orm_api -- --ignored postgres_http
ARARA_ORM_TEST=1 cargo test --locked --no-default-features --features orm,oracle --test orm_api -- --ignored oracle_http
```

O teste inclui dois débitos concorrentes, referência duplicada, saldo insuficiente, paginação e tentativa de editar o estoque pelo endpoint cadastral.
