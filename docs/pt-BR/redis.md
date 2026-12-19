# Cache Redis

[English](../redis.md) · **Português (Brasil)** · [Todos os guias](README.md)

Os projetos gerados pela CLI já habilitam o cache de leitura. Para ativá-lo, configure a conexão antes de executar `cargo run -- serve`. Em aplicações próprias, habilite a feature `redis` do Arara. O ORM continua independente do Redis.

```sh
export ARARA_REDIS_URL=redis://127.0.0.1:6379/0
export ARARA_REDIS_PREFIX=loja:dev:pg:v1
export ARARA_REDIS_TTL_SECONDS=60
```

| Variável | Comportamento |
| --- | --- |
| `ARARA_REDIS_URL` | Ausente desativa o cache. Aceita `redis://` e `rediss://` para um servidor Redis. Uma URL vazia gera erro. |
| `ARARA_REDIS_PREFIX` | Padrão `arara`. Aceita de 1 a 64 caracteres ASCII entre letras, dígitos, ponto, hífen, `_` e `:`. |
| `ARARA_REDIS_TTL_SECONDS` | Padrão de 60 segundos. Aceita de 1 a 86400. A leitura de um item não renova o prazo. |

Use prefixos diferentes para bancos, ambientes e versões incompatíveis da representação JSON. Se o Redis ficar em outra máquina, prefira `rediss://` com certificado válido. Quando a URL contiver uma senha, injete-a pelo gerenciador de segredos. O Redis precisa aceitar `GET`, `MGET` e `SET` no prefixo da aplicação, além dos comandos de conexão do cliente. Os nomes do recurso, do escopo e da consulta entram na chave como resumos SHA-256. **Os valores armazenados contêm o JSON da resposta em claro.** Restrinja o acesso ao servidor.

## Comportamento das rotas

O CRUD verifica as permissões do [Keycloak](keycloak.md) antes de consultar o cache. A aplicação separa as respostas por recurso, emissor, usuário e chave da consulta, incluindo paginação. Em desenvolvimento local sem autenticação, o escopo é compartilhado. O cache não armazena tokens. A separação das chaves não substitui filtros de acesso aos dados no banco.

Confira o cabeçalho `X-Arara-Cache` em leituras bem-sucedidas. A primeira solicitação a uma página ausente retorna `MISS`. Repita a consulta com o mesmo usuário antes do vencimento para obter `HIT`. Depois de um POST, PUT ou DELETE bem-sucedido, a próxima leitura do recurso volta a consultar o banco.

```sh
printf 'Authorization: Bearer %s\n' "$TOKEN" | curl -i --header @- 'http://127.0.0.1:3000/produtos?page=1&per_page=20'
```

`BYPASS` indica uma resposta do banco sem uso do cache, por exemplo quando o Redis está desativado ou indisponível ou quando o JSON supera 2 MiB. A configuração é validada ao iniciar e a primeira operação abre a conexão. Cada operação do cache tem um limite de espera de 500 ms.

## Rotas próprias

Após autorizar o pedido, use `RedisCache::lookup(resource, scope, key)`. Passe um nome de recurso fixo, um escopo com os fatores de autorização que afetam a resposta e uma chave que cubra os filtros. Em `Lookup::Hit(value)`, use o JSON recebido. Em `Lookup::Miss(ticket)`, consulte o banco e chame `cache.store(ticket, &value).await` somente para respostas de sucesso. Em caso de falha de leitura do cache, consulte o banco diretamente.

Chame `cache.invalidate(resource).await` após o commit de cada gravação. A operação troca a geração de todas as páginas e itens do recurso em todos os escopos. Um ticket emitido antes da invalidação só preenche a geração antiga. Os dados antigos expiram pelo TTL. A chave de geração expira em até 24 horas e sua recriação causa uma nova consulta ao banco.

**O cache tem consistência eventual.** O commit SQL e a invalidação são operações separadas. Se a invalidação falhar, a instância que registrou a falha tentará novamente antes de servir outra leitura desse recurso. Outras instâncias podem continuar a ver dados antigos até a invalidação ou a expiração. Alterações por SQL direto ou outras aplicações também precisam de invalidação. Deixe o cache desativado se a leitura exigir consistência imediata.

## Teste com Redis descartável

Inicie um servidor local no primeiro terminal e execute o teste na raiz do repositório em outro. O teste usa um prefixo aleatório e apaga a própria chave de geração com `DEL` para simular uma expulsão. Confira também o vencimento do TTL, o isolamento entre escopos e o preenchimento tardio após uma escrita.

```sh
redis-server --bind 127.0.0.1 --port 16379 --save '' --appendonly no
```

```sh
ARARA_REDIS_TEST_URL=redis://127.0.0.1:16379/0 \
  cargo test --locked -p arara --no-default-features --features redis --lib redis_live -- --ignored
```
