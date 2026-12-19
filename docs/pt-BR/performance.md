# Benchmarks e carga HTTP

[English](../performance.md) · **Português (Brasil)** · [Todos os guias](README.md)

No teste local da v0.9, **8 clientes sustentaram 13.544 respostas válidas por segundo** com p95 de 0,807 ms. Com 32 clientes a vazão mediana caiu para 12.985 req/s e o p95 subiu para 3,071 ms. Nessas condições, aumentar a concorrência para 32 elevou a espera sem ganho de vazão. O gerador Python divide a máquina com o servidor e também pode limitar o resultado.

## Carga de desenvolvimento

O [gerador](../../perf/load.py) inicia o [servidor](../../examples/load_target.rs) em uma porta livre de `127.0.0.1` e o encerra ao terminar. A interface não aceita URLs de destino e o cliente não segue redirecionamentos. As [rotas de teste](../../perf/routes.rs) usam os filtros do Arara, um catálogo em memória e injeção de dependências. Em cada grupo de quatro requisições o cliente faz uma leitura de texto em `GET /ping`, duas consultas com parâmetro de rota em `GET /produtos/42` e uma cotação com JSON em `POST /cotacao`.

Execute na raiz do Arara, em Linux com Cargo e Python 3.12. Para usar um ambiente Python já preparado, basta dispor de `aiohttp`.

```sh
venv=$(mktemp -d)
python3 -m venv "$venv"
. "$venv/bin/activate"
python3 -m pip install aiohttp==3.14.5
cargo build --release --locked --no-default-features --example load_target
python3 tests/load_test.py
python3 perf/load.py --clients 1 8 32 --requests 10000 --warmup 1000 --rounds 3 > carga.json
```

Se o Cargo usa uma pasta de build personalizada, exporte `CARGO_TARGET_DIR` para que o gerador encontre o binário. Os [testes do gerador](../../tests/load_test.py) conferem os percentis, o desconto de falhas na vazão, os limites, o contrato de resposta, o erro 422 do DTO e o código de saída ao violar uma meta.

### Resultados com HTTP/1.1

Foram 90.000 requisições medidas e 3.000 de aquecimento. Cada nível de concorrência usou uma sessão nova com conexões persistentes e 1.000 requisições iniciais excluídas das estatísticas. As colunas de vazão e percentis mostram a mediana de cada indicador em três rodadas de 10.000 requisições. A faixa apresenta a menor e a maior vazão observadas. Consulte as [medições por rodada](../../perf/reference-http.json).

| Clientes | Req/s válidas | Faixa em req/s | p50 em ms | p95 em ms | p99 em ms | Erros |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 8.255 | 6.803–10.827 | 0,102 | 0,193 | 0,332 | 0 |
| 8 | 13.544 | 12.520–15.832 | 0,567 | 0,807 | 1,433 | 0 |
| 32 | 12.985 | 11.946–15.446 | 2,369 | 3,071 | 3,874 | 0 |

O modelo é de carga fechada. Cada cliente espera a resposta antes de iniciar a chamada seguinte. A latência vai do envio pelo cliente até a leitura integral do corpo e inclui o escalonamento do gerador. Os percentis usam a posição `ceil(p × n / 100)` na série ordenada, incluindo falhas. A vazão divide o número de respostas válidas pelo tempo total da rodada. A validação exige status 200, identificador de requisição hexadecimal de 32 caracteres e corpo exato. O relatório separa erros de transporte, timeout, status, cabeçalho e conteúdo.

### Critérios para automação

O processo termina com código diferente de zero se uma requisição falhar ou uma rodada ficar fora dos limites fornecidos. Este exemplo usa metas ilustrativas para uma verificação rápida. Calibre as metas em um executor estável.

```sh
python3 perf/load.py --clients 8 --requests 5000 --warmup 500 --rounds 2 \
  --max-p95-ms 10 --min-rps 1000
```

O roteiro limita a carga a 64 clientes por nível, oito níveis e 500.000 requisições medidas no total. Cada chamada tem prazo de dois segundos e o roteiro inteiro de 120 segundos. O servidor solicita encerramento após 150 segundos caso o gerador seja interrompido.

## Benchmark do roteador em memória

O [benchmark Rust](../../benches/http.rs) executa as mesmas rotas via `Router::oneshot` com uma requisição por vez em uma thread Tokio. Cada amostra inclui a criação da requisição, clonagem do roteador, filtros, handler e consumo do corpo, sem sockets. O tempo da rodada também cobre as verificações de correção. O programa interrompe a medição se receber status, cabeçalho ou corpo inesperado.

```sh
for rodada in 1 2 3; do
    ARARA_BENCH_SAMPLES=50000 cargo bench --locked --no-default-features --bench http
done > roteador.jsonl
```

São 50.000 amostras por rota em cada rodada e 2.000 de aquecimento por rota antes de cronometrar. A tabela mostra a mediana por indicador das [três rodadas](../../perf/reference-router.jsonl), com 450.000 amostras válidas. Os arquivos brutos registram latências em nanossegundos.

| Operação | Op/s | p50 em µs | p95 em µs | p99 em µs |
| --- | ---: | ---: | ---: | ---: |
| `GET /ping` | 210.875 | 3,866 | 4,697 | 5,619 |
| `GET /produtos/42` | 233.220 | 4,227 | 4,937 | 5,939 |
| `POST /cotacao` | 183.553 | 4,967 | 5,569 | 6,650 |

## Ambiente e limites

A medição usou uma máquina virtual Linux 6.18.64 compartilhada, CPU AMD EPYC 9V45 com nove processadores lógicos visíveis, Rust 1.98.0, Python 3.12.16 e aiohttp 3.14.5. O servidor HTTP usa duas threads de trabalho Tokio. Os binários foram otimizados e compilados sem as features opcionais.

A variação entre rodadas desaconselha inferir custos pequenos pela posição relativa das rotas. Use estes dados para orientar investigações locais. Para dimensionar uma aplicação, repita a carga com o fluxo real de negócio e gerador independente. Esta série não inclui banco de dados, Keycloak, gateway, TLS, chamadas a outros serviços ou persistência de eventos.
