# Feature flags e resiliência

[English](../policies.md) · **Português (Brasil)** · [Todos os guias](README.md)

Use uma flag para controlar a disponibilidade de um recurso e uma política de resiliência para limitar o custo de chamar outro serviço. São operações independentes. Para executar o [exemplo local](../../examples/policies.rs) na raiz do framework, rode o comando abaixo.

```sh
cargo run --locked --no-default-features --features flags --example policies
```

## Liberar uma rota por etapas

Em uma [API gerada](cli.md) com Keycloak configurado, o exemplo libera a consulta para cerca de 20% dos sujeitos do tenant `acme`. O cliente precisa do papel `produtos:read` e de `tenant:acme`. O destino precisa ser confiável e aceitar a audiência do token.

```sh
export ARARA_SERVICES='catalogo=https://catalogo.example.org'
export ARARA_FLAGS='{"consulta.v2":{"enabled":true,"tenants":["acme"],"percentage":20}}'
export ARARA_GATEWAY_ROUTES='[{"prefix":"/gateway/consulta","service":"catalogo","upstream_path":"/produtos","methods":["GET"],"role":"produtos:read","tenant":true,"forward_bearer":true,"flag":"consulta.v2"}]'
export ARARA_RESILIENCE='{"catalogo":{"max_concurrent":32,"attempts":3,"timeout_ms":800,"total_ms":2500,"backoff_ms":40}}'
cargo run -- serve
```

O [gateway](gateway.md) verifica a permissão antes da flag. Se a regra estiver desligada, ausente ou não contemplar o solicitante, devolve 404 sem chamar o destino. Uma rota pública não usa cabeçalhos de identidade como fonte de atributos. Uma rota sem `tenant:true` não recebe o identificador de tenant para essa decisão. Os endpoints REST diretos precisam de sua própria política de acesso.

### Formato das regras

```json
{
  "ofertas": true,
  "promocao": false,
  "consulta.v2": {
    "enabled": true,
    "tenants": ["acme"],
    "subjects": ["cliente-42", "cliente-51"],
    "percentage": 100
  }
}
```

As listas opcionais usam correspondência literal. Uma lista ausente ou vazia não restringe a seleção. Quando mais de um filtro está presente, todos precisam coincidir. Uma porcentagem de 1 a 99 usa um valor estável calculado sobre o nome da flag, o tenant e o `sub` verificado, sem sorteio por requisição. Sem um sujeito, a liberação parcial é negada. Zero desliga a regra e 100 inclui todos os que passaram pelos filtros. A porcentagem efetiva em grupos pequenos pode variar.

A configuração aceita até 256 regras em 64 KiB, com nomes de até 80 caracteres ASCII entre letras, números, ponto, hífen e sublinhado. O código da aplicação pode obter `Inject<Flags>` em `serve` ou registrar `app.service(Flags::from_env()?)` em um servidor próprio. Use atributos de uma identidade autenticada.

```rust
use arara::flags::Flags;

let flags = Flags::from_json(r#"{"beta":{"enabled":true,"tenants":["acme"]}}"#)?;
assert!(flags.enabled("beta", Some("acme"), Some("42")));
flags.replace(r#"{"beta":false}"#)?;
assert!(!flags.enabled("beta", Some("acme"), Some("42")));
```

`replace` publica uma configuração validada para todos os clones no processo. Um erro preserva a configuração anterior. A variável de ambiente é lida na inicialização. Distribua a mesma versão a todas as réplicas para manter a seleção consistente. As flags não concedem permissões.

## Retry, Bulkhead e Timeout

`ARARA_RESILIENCE` associa uma política ao nome exato do serviço no [catálogo](discovery.md). Uma entrada cria um limite compartilhado entre os clones do catálogo e seu gateway no mesmo processo. Cada serviço possui permissões próprias. Sem entrada, mantém-se o comportamento de uma única chamada com o circuito existente.

| Opção | Padrão | Regra |
| --- | ---: | --- |
| `max_concurrent` | 64 | 1 a 65.535 operações por processo, incluindo períodos de espera. Sem vaga, falha imediatamente |
| `attempts` | 1 | 1 a 8 tentativas no total, incluindo a primeira |
| `timeout_ms` | 3000 | Prazo máximo de cada tentativa, de 1 até `total_ms` |
| `total_ms` | 6000 | Orçamento total de 1 a 300.000 ms, incluindo descoberta, novas tentativas e esperas |
| `backoff_ms` | 50 | Teto da primeira espera, de 1 a 60.000 ms. O teto dobra até 60 segundos, com sorteio na metade superior da janela |

Apenas `GET` e `HEAD` do gateway e `Discovery::get` admitem repetição automática. Os casos cobertos são falhas de transporte, timeouts, 502, 503 e 504 do destino. O gateway também traduz respostas incompatíveis em 502. Respostas 4xx, inclusive 429, não provocam repetição. Cada tentativa volta a selecionar uma origem. Um circuito aberto ou a falta de uma instância encerra a operação. O gateway devolve 503 quando o limite de concorrência foi alcançado e 504 quando o prazo se esgota.

O prazo de três segundos do circuito padrão continua valendo em cada chamada. Também valem os prazos HTTP externos. Se o timeout da política for menor, o cancelamento pode acontecer antes de o circuito registrar uma falha. A política só limita trabalho assíncrono que devolve controle ao runtime. O vencimento de um prazo não desfaz alterações já iniciadas no destino.

Fora do gateway, `arara::resilience::Policy::once` aplica concorrência e prazo a uma operação executada uma vez. `Policy::retry` recebe uma função que recria a operação e um predicado para os erros transitórios. Timeouts também são repetidos até o limite. Use `retry` somente com operações seguras para repetição. A ausência de fila no bulkhead é intencional. O cliente pode decidir como tratar `Failure::Busy`.

## Testes

```sh
cargo test --locked --no-default-features --features flags --lib flags::
cargo test --locked --no-default-features --features gateway --test gateway --test resilience
```
