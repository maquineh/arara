# Carga da API gerada

[English](../carga-integrada.md) · **Português (Brasil)** · [Todos os guias](README.md)

O [gerador](../../perf/stack.py) mede a aplicação `loja` em modo `release` com PostgreSQL via TLS, Keycloak, cache Redis e auditoria HTTP e SQL. O [benchmark de rotas](performance.md) continua disponível para medir o custo das rotas em memória.

## Referência local da v1.0.0

Foram **18.432 requisições medidas sem falhas**. Com 16 clientes, a mediana de vazão foi de 7.484,52 respostas válidas por segundo. O p95 das consultas ao produto ficou em 1,465 ms com `HIT` e em 3,613 ms com `MISS`, reunindo as três rodadas desse nível.

Cada coluna da tabela mostra a mediana das três rodadas. Os [resultados por rodada e operação](../../perf/stack-reference.json) trazem os tempos em nanossegundos.

| Clientes | Respostas válidas/s | p50 (ms) | p95 (ms) | p99 (ms) | Falhas |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 1.224,22 | 0,550 | 1,465 | 3,812 | 0 |
| 8 | 5.805,38 | 1,071 | 2,048 | 3,153 | 0 |
| 16 | 7.484,52 | 1,583 | 2,828 | 3,334 | 0 |

A auditoria registrou 19.218 acessos, contando 768 requisições de aquecimento, uma consulta ao OpenAPI, uma tentativa sem credencial e 16 criações de produto. As 4.816 gravações, incluindo as criações e atualizações de aquecimento, coincidiram com a trilha SQL. Os 16 registros finais conferiram com os valores esperados.

O ensaio curto usou Linux, Rust 1.98.0, Python 3.12.16, aiohttp 3.14.5, Keycloak 26.4.2, Redis 7.4.8 e PostgreSQL 17.12 com TLS 1.3. Cliente, API e serviços compartilharam a mesma máquina. A vazão com 16 clientes variou de 6.562,47 a 7.903,24 respostas/s. Estes números descrevem a execução local com carga sincronizada. Para dimensionar produção, meça por períodos mais longos com a rede, a proporção de escritas e a concorrência reais.

## Como reproduzir

Use Linux com Rust, Python 3.12, `psql`, Java 21 e uma distribuição limpa do Keycloak descompactada, conforme o [roteiro da API](testes-api.md). Prepare PostgreSQL com TLS e Redis descartáveis. Execute os comandos na raiz do Arara.

| Variável | Valor esperado |
| --- | --- |
| `KEYCLOAK_HOME` | Caminho da distribuição sem banco local nem integrações externas |
| `ARARA_POSTGRES_URL` | `postgresql://usuario:senha@127.0.0.1:5432/arara_test?sslmode=require`, com credenciais de teste injetadas pelo ambiente e permissão para criar schemas |
| `ARARA_POSTGRES_CA` | Caminho do certificado PEM confiável para o servidor com IP `127.0.0.1` |
| `ARARA_REDIS_URL` | `redis://127.0.0.1:6379`, com a porta do Redis de teste |
| `ARARA_STACK_REPORT` | Opcional. Arquivo novo para o relatório, por padrão `stack-results.json` |

O [executor](../../tests/stack_load.py) restringe destinos a `127.0.0.1` com porta explícita. A API escuta em porta aleatória. O cliente HTTP ignora proxies do ambiente e não segue redirecionamentos. Use um usuário exclusivo do banco de teste. Codifique os caracteres reservados das credenciais na URL.

```sh
set -eu
work=$(mktemp -d)
python3 -m venv "$work/venv"
. "$work/venv/bin/activate"
python3 -m pip install aiohttp==3.14.5
python3 tests/stack_test.py
cargo install --locked --path crates/arara-cli --root "$work/tools"
export PATH="$work/tools/bin:$PATH"
arara new "$work/loja" --db postgres --arara-path "$PWD"
(
  cd "$work/loja"
  arara generate crud produto nome:string:min=2:max=120 preco:i64:min=0 ativo:bool
  arara generate crud cliente nome:string email:email
  arara generate crud categoria nome:string:max=80
  cargo generate-lockfile
  cargo build --release --locked --target-dir "$work/target" -j2
)
ARARA_CLI_E2E=1 ARARA_STACK_LOAD=1 python3 tests/keycloak_e2e.py "$work/target/release/loja"
```

Com `ARARA_STACK_LOAD=1`, o [roteiro do Keycloak](../../tests/keycloak_e2e.py) executa somente a carga integrada. Ele cria um realm temporário e emite os tokens de leitor e editor antes da medição. Cada requisição autenticada passa pela validação do token e autorização do tenant `acme`. A emissão de tokens fica fora da vazão medida.

O executor cria um schema aleatório, aplica as migrations e inicia o servidor com GraphQL e auditoria habilitados. O cache usa prefixo exclusivo e expiração. Ao encerrar, o executor remove o schema de teste e descarta a chave de auditoria e o log HTTP temporário. Um encerramento forçado pode impedir a limpeza. Descarte os serviços depois do teste.

## O que é medido

A preparação confere os três recursos no OpenAPI, exige HTTP 401 sem token e cria 16 produtos. A carga usa um produto por cliente e muda seu preço em cada ciclo. As gravações ocorrem em paralelo. O grupo espera todas as gravações antes das leituras, pois uma nova geração do cache de produtos invalida inclusive os outros IDs. Se a geração mudar durante a consulta, o serviço pode responder `BYPASS`. A sincronização permite exigir resultados precisos de `MISS` e `HIT`.

| Etapa | Verificação |
| --- | --- |
| `PUT /produtos/{id}` | O editor recebe os campos e o novo preço |
| `GET /produtos/{id}` | O leitor recebe os mesmos campos com `X-Arara-Cache: MISS` |
| `POST /graphql` | `produtosById` retorna o registro atualizado, com ID e preço como strings, sem erros e com `Cache-Control: no-store` |
| `GET /produtos/{id}` | O leitor recebe os mesmos campos com `X-Arara-Cache: HIT` |

Cada nível de 1, 8 e 16 clientes começa com 256 requisições de aquecimento. Depois, três rodadas de 2.048 requisições por nível perfazem **18.432 requisições medidas**. A vazão é o número de respostas válidas dividido pelo tempo da rodada, incluindo as esperas entre etapas. A latência de cada tentativa vai do envio até a leitura do corpo. Os percentis usam a posição inteira imediatamente superior, incluindo falhas. Em `by_operation`, cada distribuição combina as três rodadas do nível.

Erros de transporte, timeout de 3 segundos, status incorreto, JSON inválido, dados divergentes ou estado inesperado do cache reprovam o teste. O p95 por rodada precisa ficar em até 2 segundos. Esse limite amplo serve para detectar regressões graves. O processo retorna código diferente de zero em caso de falha. Falhas de preparação ou aquecimento interrompem o teste antes de gerar o relatório.

Após a carga, o executor compara os dados finais pelo `psql` com TLS `verify-full`. Confere também os IDs únicos dos acessos HTTP, o acesso negado e a correspondência entre a requisição, o método e o ator de cada escrita e a auditoria transacional. O relatório registra apenas contagens dessa conferência.
