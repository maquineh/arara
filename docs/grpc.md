# gRPC no Arara

A feature `grpc` usa Tonic e Protocol Buffers sobre HTTP/2. A aplicação abre uma porta própria para gRPC e pode continuar servindo HTTP na porta usual. A feature `platform` habilita a integração no comando `serve` da API gerada. As rotas REST existentes continuam com seus contratos HTTP. Serviços de negócio em gRPC têm contratos e handlers próprios.

## Teste rápido

Na raiz do framework, o [exemplo](../examples/grpc.rs) inicia um servidor em loopback com porta e token temporários. O cliente consulta a saúde, chama `GetInfo` e encerra o servidor.

```sh
cargo run --locked --no-default-features --features grpc --example grpc
```

Para manter o servidor de exemplo ativo até Ctrl+C, use as variáveis do ambiente.

```sh
export ARARA_GRPC_BIND=127.0.0.1:50051
export ARARA_GRPC_TOKEN="$(openssl rand -hex 32)"
cargo run --locked --no-default-features --features grpc --example grpc -- serve
```

Em uma aplicação criada com `arara new`, use as mesmas variáveis e inicie `cargo run -- serve` após configurar o banco, aplicar as migrations e configurar a autenticação HTTP. A API gerada executa os dois servidores. Os comandos `plan` e `migrate` não abrem a porta gRPC.

| Variável | Efeito |
| --- | --- |
| `ARARA_GRPC_BIND` | IP e porta, por exemplo `127.0.0.1:50051`. Sem essa variável, o servidor gRPC fica desligado. |
| `ARARA_GRPC_TOKEN` | Segredo exclusivo de serviço, obrigatório ao ativar a porta. Aceita de 32 a 256 caracteres ASCII entre letras, números, `_` e `-`. |
| `ARARA_GRPC_CERT` | Caminho do arquivo PEM da cadeia do certificado do servidor. |
| `ARARA_GRPC_KEY` | Caminho do arquivo PEM com a chave privada. |

O servidor exige TLS quando o IP de escuta está fora de loopback. Configure certificado e chave juntos e faça o cliente confiar na autoridade que assinou o certificado. Em contêineres, monte os dois arquivos a partir de um Secret e use um certificado com o nome DNS do serviço no SAN.

## Contratos e permissões

| RPC | Acesso | Resposta |
| --- | --- | --- |
| `grpc.health.v1.Health/Check` | Livre no listener gRPC | Estado do servidor para nome vazio ou do serviço indicado. Um nome desconhecido produz `NOT_FOUND` |
| `grpc.health.v1.Health/Watch` | Bearer | Stream com mudanças de estado, incluindo `NOT_SERVING` durante o encerramento |
| `arara.v1.Runtime/GetInfo` | Bearer | Nome, versão do Arara, segundos de atividade e serviços registrados |
| Métodos adicionados por `Grpc::service` | Bearer | Contrato definido pela aplicação |

O [contrato Runtime](../proto/runtime.proto) permite gerar clientes em outras linguagens. Envie o metadado `authorization` com o valor `Bearer <token>` uma única vez. O servidor recusa credenciais ausentes, inválidas ou duplicadas com `UNAUTHENTICATED`. O método `arara::grpc::authorized(mensagem, token)` monta o pedido Rust. O segredo é removido antes de chamar o handler.

A credencial é compartilhada pelos serviços desse listener. Cada cliente autorizado pode chamar todos os métodos protegidos. Quando houver regras por usuário, tenant ou operação, valide a identidade e as permissões no serviço de negócio. O RBAC HTTP do Keycloak não se aplica automaticamente aos RPCs. O serviço de saúde representa a atividade do servidor e os serviços registrados. Ele não verifica banco, Kafka ou RabbitMQ.

## Registrar um serviço

O [catálogo de exemplo](../proto/catalogo.proto) descreve `Consultar` com uma resposta e `Listar` com um stream de produtos. Consulte a [implementação executável](../tests/grpc.rs) com a trait `Catalogo` e o cliente gerado. Em um servidor próprio, registre `CatalogoServer::new(Estoque)` antes de iniciar. Cada nome de serviço deve ser único.

```rust
use arara::grpc::Grpc;

let grpc = Grpc::from_env("loja")?.ok_or("gRPC desativado")?;
let server = grpc
    .service(CatalogoServer::new(Estoque))?
    .start()
    .await?;
let monitor = server.monitor();
println!("Serviços registrados {:?}", monitor.snapshot().services);
tokio::signal::ctrl_c().await?;
server.shutdown().await?;
```

Mantenha `Running` enquanto o servidor estiver ativo. `start` vincula a porta antes de retornar. `shutdown` sinaliza a drenagem e aguarda por até três segundos. Um stream que continue aberto pode fazer a operação devolver `Error::Drain`. O servidor aplica timeout de 30 segundos para produzir a resposta inicial. A duração posterior dos streams depende do handler e do cliente.

O [Arara Admin](admin.md) recebe `GrpcMonitor` do projeto gerado. Os contadores por instância incluem verificações de saúde e recusas de autenticação. A contagem de erros considera status de falha nos cabeçalhos ou trailers e falhas de leitura do corpo, sem acumular mensagens de streams. Não registra metadados, tokens ou corpos. Os contadores medem chamadas que chegaram ao roteador. Falhas de handshake e desconexões antes do status final podem ficar fora da medição.

## Testar e regenerar

Os fontes Rust gerados estão no repositório. A compilação normal não exige `protoc`. Para atualizar os dois contratos, instale `protoc` no PATH ou defina `PROTOC` com o caminho do binário. O [script](../proto/generate.sh) usa `tonic-prost-build` 0.14.11 em uma pasta temporária.

```sh
sh proto/generate.sh
cargo test --locked --no-default-features --features grpc --test grpc
```

O [teste de interoperabilidade](../tests/grpc_tls.py) usa Python, OpenSSL e um certificado temporário. Gera o cliente Python a partir de `runtime.proto`, abre o servidor Rust com TLS em loopback e valida a recusa sem token e a leitura autorizada da versão.

```sh
python3 -m venv /tmp/arara-grpc-venv
. /tmp/arara-grpc-venv/bin/activate
python3 -m pip install grpcio grpcio-tools
cargo build --locked --no-default-features --features grpc --example grpc
python3 tests/grpc_tls.py "${CARGO_TARGET_DIR:-target}/debug/examples/grpc"
```
