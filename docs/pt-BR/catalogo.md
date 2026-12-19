# Catálogo de produtos com Arara ORM

[English](../catalogo.md) · **Português (Brasil)** · [Todos os guias](README.md)

O [exemplo catalogo.rs](../../crates/arara-orm/examples/catalogo.rs) roda no terminal, sem servidor web. Ele mostra o SQL previsto para três modelos e permite aplicar a estrutura separadamente. A demonstração grava e consulta os produtos dentro de uma transação que termina com rollback.

## Escolha o banco

Use um esquema exclusivo de desenvolvimento e siga o [guia dos drivers](bancos.md). O comando `up` precisa de permissão para criar as tabelas e, no Oracle, de quota no tablespace. A demonstração exige que as três tabelas estejam vazias. O exemplo lê as variáveis do processo.

### PostgreSQL

Defina `ARARA_POSTGRES_URL` e, se necessário, `ARARA_POSTGRES_CA`. Execute na raiz da distribuição.

```sh
cargo run --locked -p arara-orm --example catalogo -- postgres
cargo run --locked -p arara-orm --example catalogo -- postgres up
cargo run --locked -p arara-orm --example catalogo -- postgres plan
cargo run --locked -p arara-orm --example catalogo -- postgres demo
```

### Oracle

Configure o [Oracle Client](oracle-orm.md), `ARARA_ORACLE_USER`, `ARARA_ORACLE_PASSWORD` e `ARARA_ORACLE_DSN`.

```sh
cargo run --locked -p arara-orm --no-default-features --features oracle --example catalogo -- oracle
cargo run --locked -p arara-orm --no-default-features --features oracle --example catalogo -- oracle up
cargo run --locked -p arara-orm --no-default-features --features oracle --example catalogo -- oracle plan
cargo run --locked -p arara-orm --no-default-features --features oracle --example catalogo -- oracle demo
```

## O que verificar

1. **Plano inicial.** A ação padrão é `plan`. Em um esquema novo, confira os três comandos de criação de `demo_categorias`, `demo_produtos` e `demo_variantes`. Esse passo consulta o catálogo do banco sem alterar o esquema.
2. **Criação.** A ação `up` chama `auto_migrate` para cada modelo. A próxima execução de `plan` deve mostrar `Comandos pendentes = 0`. Cada chamada é independente. Uma falha posterior pode deixar as primeiras tabelas instaladas. Confira o esquema antes de tentar novamente.
3. **Gravação em lotes.** A ação `demo` cria a categoria Papelaria. O hook `before_create` remove espaços nas extremidades dos nomes e rejeita nomes vazios. Os dois produtos passam por esse hook individualmente. As três variantes usam lotes de até duas linhas, com chaves manuais.
4. **Exclusão lógica.** O campo `excluido_em` de Caneta recebe a marca de exclusão. A consulta `only_deleted()` conta um produto. Ao carregar Papelaria com um preload de produtos e suas variantes, o programa verifica que somente Caderno e suas duas cores aparecem.
5. **Restauração.** Depois de `restore()`, a consulta encadeada volta a incluir Caneta e sua variante preta. O programa encerra a transação com rollback. As tabelas instaladas por `up` permanecem disponíveis para repetir `demo`.

A saída esperada da última etapa é a seguinte.

```text
Após excluir Caneta, o preload retornou apenas Caderno e suas duas variantes.
Papelaria / Caderno / azul, verde
Papelaria / Caneta / preta
Demonstração concluída e transação revertida.
```

As colunas `categoria_id` e `produto_id` indicam ao preload como associar as linhas. Para impor integridade referencial e criar índices no banco, inclua as restrições e os índices em [migrations versionadas](migrations.md).
