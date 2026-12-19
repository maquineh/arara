# Distribuição da v1.0.0

[English](../publicacao.md) · **Português (Brasil)** · [Todos os guias](README.md)

O [repositório](https://github.com/maquineh/arara) mantém os nomes dos pacotes para consumidores por Git. O crates.io já possui pacotes de outro projeto chamados `arara` e `arara-macros`. Para evitar colisão, a distribuição usa os nomes abaixo. A licença do código do Arara é [MIT](../../LICENSE-MIT) ou [Apache-2.0](../../LICENSE-APACHE), à escolha de quem usa. Os componentes distribuídos com o Swagger UI mantêm os [avisos de terceiros](../../src/swagger/NOTICE).

| Pacote público planejado | Versão | Uso |
| --- | --- | --- |
| `arara-web` | 1.0.0 | Framework com nome Rust `arara` |
| `arara-web-macros` | 1.0.0 | Macros reexportadas pelo framework |
| `arara-cli` | 1.0.0 | Executável `arara` |
| `arara-db` | 0.4.0 | PostgreSQL e Oracle |
| `arara-orm-derive` | 0.4.0 | Derive do modelo |
| `arara-orm` | 0.4.1 | ORM independente |

A distribuição pública exige uma credencial do mantenedor. A simulação não reserva nomes. O Operator continua sendo um binário de implantação com workspace separado.

## Validar sem publicar

Na raiz do checkout da tag, use Linux, Bash, Python 3.11 ou superior, Cargo 1.98, tar, compiladores C e C++, Make, pkg-config e bibliotecas de desenvolvimento de OpenSSL e zlib.

```sh
cargo test --locked --workspace --all-features
cargo test --locked --manifest-path operator/Cargo.toml
bash release/publish.sh check
bash release/publish.sh --dry-run
```

Os manifestos do checkout usam `publish = false` para impedir o envio com nomes conflitantes. A [preparação](../../release/stage.py) cria um workspace temporário com versões exatas para as dependências internas, licenças, assets da CLI, exemplos e dados do framework. Não inclui arquivos de ambiente, credenciais, o diretório Git ou relatórios de carga. Os pacotes ficam em `target/package` ou no caminho correspondente do `CARGO_TARGET_DIR`.

O [teste de consumo](../../release/smoke.sh) extrai os seis arquivos `.crate`, instala a CLI, gera uma aplicação e conecta os pacotes locais via `[patch.crates-io]`. Compila os exemplos, exporta os dois contratos e gera os SDKs. O modo `--dry-run` também consulta o índice oficial e simula `cargo publish`.

## Enviar ao registro público

Para a primeira publicação, configure uma conta do mantenedor com e-mail verificado e um token do crates.io autorizado a criar os seis pacotes. Injete `CARGO_REGISTRY_TOKEN` via gerenciador de segredos. Mantenha a credencial fora do histórico, arquivos versionados e argumentos de linha de comando. Execute `bash release/publish.sh --publish` no checkout revisado. O script exige a credencial, repete as verificações e então envia o workspace ao crates.io. A publicação torna o conteúdo dos pacotes público mesmo com o GitHub privado. Se houver uma falha parcial, verifique as versões e os proprietários no registro antes de retomar.

O [fluxo manual](../../.github/workflows/arara-release.yml) permite escolher `simular`, `oracle19c` ou `publicar`. As duas últimas operações exigem selecionar a tag `v1.0.0`. Para publicar, use o ambiente protegido `crates-io` com o secret `CARGO_REGISTRY_TOKEN`. O roteiro [Oracle 19c](oracle19c.md) é independente. Nenhum push ou criação de tag dispara o envio.

Depois de confirmar os pacotes e a propriedade no índice, instale a CLI com `cargo install arara-cli --locked --version 1.0.0`. Para aplicações novas, use `arara new loja --registry`. A dependência fica assim no projeto consumidor.

```toml
[dependencies]
arara = { package = "arara-web", version = "1.0.0", default-features = false, features = ["platform", "postgres"] }
```

Enquanto a publicação estiver pendente, use `cargo install --locked --path crates/arara-cli` e `arara new loja --arara-path "$PWD"` a partir do checkout.
