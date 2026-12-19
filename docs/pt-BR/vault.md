# HashiCorp Vault

[English](../vault.md) · **Português (Brasil)** · [Todos os guias](README.md)

O Arara carrega um segredo [KV v2](https://developer.hashicorp.com/vault/api-docs/secret/kv/kv-v2) antes de abrir os pools do PostgreSQL ou Oracle. A [CLI](cli.md) inclui essa integração nos projetos criados com `platform`, ativo por padrão. Os comandos `plan`, `migrate` e `serve` usam o cofre. A exportação local de contratos OpenAPI e GraphQL funciona sem rede e sem credenciais.

## Configurar um serviço

Reserve um caminho por serviço e ambiente. Por exemplo, no mount `secret`, guarde em `producao/loja` um objeto com `ARARA_POSTGRES_URL` e `ARARA_AUDIT_KEY`. Use strings de uma linha, não vazias. Siga os requisitos do [driver do banco](bancos.md) e da [auditoria](audit.md). Proteja também a gravação nesse caminho, pois quem puder alterar as URLs controla o destino das conexões.

A identidade da aplicação precisa apenas de leitura no caminho de dados. Uma política HCL mínima para esse exemplo é a seguinte.

```hcl
path "secret/data/producao/loja" {
  capabilities = ["read"]
}
```

Monte o arquivo do token com acesso restrito ao processo e a CA do Vault em modo somente leitura. Execute os comandos abaixo no diretório da aplicação gerada, com o Keycloak já configurado para `serve`.

```sh
export ARARA_VAULT_ADDR=https://vault.example.org:8200
export ARARA_VAULT_CA=/run/vault/ca.pem
export ARARA_VAULT_PATH=producao/loja
export ARARA_VAULT_TOKEN_FILE=/run/vault/token
export ARARA_VAULT_REQUIRED=ARARA_POSTGRES_URL,ARARA_AUDIT_KEY
export ARARA_AUDIT=1
cargo run -- plan
cargo run -- migrate
cargo run -- serve
```

O mount padrão é `secret`. Use `ARARA_VAULT_MOUNT` para substituí-lo. O cliente acrescenta `/v1/` e `/data/` ao formar a rota. O endereço admite apenas a origem HTTPS, sem usuário, senha, caminho ou consulta. O mount e cada segmento do caminho admitem letras ASCII, números, `_`, `-` e `.`. Segmentos vazios, `.` e `..` são inválidos.

Para Oracle, configure `ARARA_VAULT_REQUIRED=ARARA_ORACLE_USER,ARARA_ORACLE_PASSWORD,ARARA_ORACLE_DSN,ARARA_AUDIT_KEY` e guarde essas quatro chaves no caminho escolhido. O Oracle Client, o wallet e `TNS_ADMIN` continuam sob responsabilidade do ambiente de execução.

## Autenticar no Kubernetes

Associe a política de leitura a uma role do [método Kubernetes](https://developer.hashicorp.com/vault/api-docs/auth/kubernetes). Restrinja a role ao namespace, à conta de serviço e à audiência do JWT projetado. No exemplo anterior, troque o arquivo de token do Vault pelas opções a seguir.

```sh
unset ARARA_VAULT_TOKEN_FILE
export ARARA_VAULT_K8S_ROLE=loja
export ARARA_VAULT_K8S_MOUNT=kubernetes
export ARARA_VAULT_K8S_JWT_FILE=/var/run/secrets/arara/token
```

O exemplo usa um volume projetado nesse caminho. Sem `ARARA_VAULT_K8S_JWT_FILE`, o cliente lê `/var/run/secrets/kubernetes.io/serviceaccount/token`. O mount de autenticação padrão é `kubernetes`. O cliente envia o JWT e a role para `POST /v1/auth/kubernetes/login` e usa o token de cliente recebido apenas na leitura do KV. Use tokens de curta duração. A inicialização dispensa renovação em segundo plano.

## Regras de inicialização

- Sem variáveis `ARARA_VAULT_*` a integração fica inativa. Com a integração ativa, opção desconhecida, configuração incompleta ou dois métodos de autenticação interrompem a inicialização.
- O segredo precisa ter pelo menos uma chave permitida. `ARARA_VAULT_REQUIRED` é uma lista opcional separada por vírgulas. Uma chave exigida precisa vir do Vault, mesmo que já exista no ambiente. Os valores válidos recebidos substituem os anteriores. As demais variáveis permanecem intactas.
- O cliente exige uma versão KV v2 positiva, disponível e sem `deletion_time`, inclusive sem exclusão agendada. Um erro de transporte ou acesso, resposta inesperada, segredo apagado ou chave proibida interrompe a inicialização antes de abrir o banco.
- A confiança TLS usa as raízes do sistema ou apenas o conjunto PEM indicado em `ARARA_VAULT_CA`. O cliente ignora proxies de ambiente e recusa redirecionamentos. Configure o endereço que atende diretamente a leitura. Só para testes locais, `ARARA_VAULT_DEV_HTTP=1` permite uma origem HTTP com IP de loopback, como `http://127.0.0.1:8200`.
- O limite de conexão é 2 s e o de cada requisição completa é 5 s. Login e leitura são requisições distintas. O cliente aceita credenciais de até 16 KiB, conjunto PEM de até 1 MiB e respostas de até 128 KiB. Os erros não incluem o corpo, o endereço ou a credencial.

| Finalidade | Chaves aceitas no KV |
| --- | --- |
| PostgreSQL | `ARARA_POSTGRES_URL` |
| Oracle | `ARARA_ORACLE_USER`, `ARARA_ORACLE_PASSWORD`, `ARARA_ORACLE_DSN` |
| Redis e serviços | `ARARA_REDIS_URL`, `ARARA_CRON_REDIS_URL`, `ARARA_DISCOVERY_URL`, `ARARA_EVENT_BUS_URL` |
| Mensageria | `ARARA_RABBITMQ_URL`, `ARARA_KAFKA_USERNAME`, `ARARA_KAFKA_PASSWORD` |
| Identidade, auditoria e endpoints | `ARARA_IDENTITY_KEY`, `ARARA_AUDIT_KEY`, `ARARA_METRICS_TOKEN`, `ARARA_GRPC_TOKEN` |

Os comandos gerados executam `arara::vault::bootstrap_sync()?` antes do Tokio. A função relança o mesmo binário com os argumentos originais e os segredos no ambiente do novo processo. Ela retira as opções `ARARA_VAULT_*`, evitando uma segunda consulta. No Unix, o PID é preservado. Nas demais plataformas, o processo original aguarda o filho. Use um executável protegido contra alterações e execute a função antes de abrir threads ou realizar efeitos externos.

**Rotação e exposição.** Reinicie as réplicas para carregar uma nova versão. O ambiente pode ser lido por processos privilegiados ou herdado por subprocessos. Restrinja diagnósticos e dumps, evite imprimir o ambiente e remova as credenciais ao lançar outros executáveis. O token do Vault e o JWT não são adicionados ao ambiente pelo cliente.

## Consumir os valores em memória

Aplicações próprias podem habilitar só a feature `vault` do crate `arara` e chamar `Vault::read` no Tokio. Cada leitura reabre o arquivo de credencial. Esta variante não relança o processo e entrega apenas os valores em memória.

```rust
use arara::vault::{Vault, VaultError};

async fn verificar_configuracao() -> Result<(), VaultError> {
    let vault = Vault::from_env()?.ok_or(VaultError::Configuration)?;
    let segredo = vault.read().await?;
    let _chave = segredo.get("ARARA_AUDIT_KEY").ok_or(VaultError::Secret)?;
    Ok(())
}
```

`Vault::from_options` recebe um `BTreeMap<String, String>` com os nomes sem o prefixo `ARARA_VAULT_`. Os valores disponíveis em `Secrets` não implementam impressão automática do conjunto.

## Reproduzir os testes

Na raiz do repositório, execute os testes Rust de autenticação, validação e erros com servidores em loopback. O teste Python exige o binário `vault` no PATH ou a opção `--vault /caminho/do/vault`. Ele inicia e encerra um Vault dev TLS próprio, gera credenciais efêmeras, cria uma política de leitura e verifica os caminhos de sucesso e falha. O teste do login Kubernetes usa um servidor simulado.

```sh
cargo test --locked --no-default-features --features vault --test vault
cargo build --locked --no-default-features --features vault --example vault
python3 tests/vault_live.py
```

Para testar também o aplicativo, acrescente `--app /caminho/do/binario/loja` ao comando Python. Compile antes a API PostgreSQL de `produto` descrita no [guia da CLI](cli.md), com `nome`, `preco` e `ativo`. Configure `ARARA_TEST_PG_URL` para um banco vazio e descartável `arara_test`, com IP de loopback e `?sslmode=require`, e `ARARA_TEST_PG_CA` para a CA do banco. O teste **cria tabelas e grava um produto**. Ele verifica o plano, a migração, a prontidão, o acesso às métricas, a escrita, a leitura e o evento de auditoria HTTP.
