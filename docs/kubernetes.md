# Kubernetes e Helm

A aplicação gerada usa a mesma imagem para `plan`, `migrate` e `serve`. O [chart Helm](../deploy/helm/arara) instala a API por padrão. Os [manifests nativos](../deploy/kubernetes) são a renderização do exemplo `loja`. Escolha uma das duas formas de instalação para cada aplicação. O banco, o Keycloak, os brokers, o Redis e o registro de imagens são externos.

## Preparar a imagem e os acessos

1. Gere o projeto com `arara new loja`, adicione os recursos e compile a imagem a partir do projeto com o [contexto do framework](docker.md). Para os recursos da plataforma, mantenha a feature `platform`. O binário deve responder a `/health/live` e `/health/ready` e aceitar os três comandos.
2. Use uma imagem já publicada em um registro acessível ao cluster. Substitua os domínios de exemplo em todas as configurações. Em produção, prefira `image.digest` com `sha256:` e os 64 dígitos hexadecimais da imagem aprovada. Se necessário, configure `image.pullSecret`.
3. Escolha um namespace existente. Provisione dois Secrets com nomes distintos e chaves que correspondam às variáveis de ambiente. Para PostgreSQL, cada um precisa de `ARARA_POSTGRES_URL` com TLS. Para CA privada, monte `databaseFilesSecret` e inclua `ARARA_POSTGRES_CA=/etc/arara/db/ca.pem`. O Secret de arquivos deve conter `ca.pem`.
4. Ajuste o emissor HTTPS, a audiência e o cliente do Keycloak. A imagem opera como UID e GID 10001, com a raiz somente para leitura e sem token da conta de serviço do Kubernetes. Reserve acesso de leitura ao certificado e às bibliotecas do cliente de banco.
5. Verifique o contexto do kubectl e as políticas do namespace. Execute primeiro a renderização local. Os comandos com `kubectl create`, `patch`, `apply` e `helm upgrade` abaixo alteram o cluster selecionado.

| Secret | Conteúdo |
| --- | --- |
| `existingSecret`, padrão `loja-runtime` | Conexão da API, permissões de leitura, gravação e consulta de metadados. Para Outbox, inclua as permissões de DML na tabela. Inclua apenas os tokens e as conexões de serviços realmente utilizados |
| `migrationSecret`, padrão `loja-ddl` | Conexão do mesmo banco com permissão para revisar e aplicar o DDL. Se usar schemas diferentes, mantenha os mesmos schemas e a mesma resolução de nomes da API |
| `databaseFilesSecret` | Arquivos de confiança compartilhados por API e Jobs, montados em `/etc/arara/db`. Não inclua credenciais administrativas nessa montagem |
| `grpc.tlsSecret` | Certificado e chave TLS do servidor gRPC nos arquivos `tls.crt` e `tls.key` |
| `ingress.tlsSecret` | Certificado e chave do host HTTPS do Ingress, consumidos pelo controlador |

Para Oracle, prepare a imagem com Instant Client compatível e o carregamento das bibliotecas nativas configurado. Defina `ARARA_ORACLE_DSN` com TCPS, `ARARA_ORACLE_USER`, `ARARA_ORACLE_PASSWORD` e `TNS_ADMIN` conforme o [guia de bancos](bancos.md). Se o wallet autenticar o usuário, separe as credenciais de execução e DDL. A montagem compartilhada de certificados serve apenas para arquivos que ambos podem ler.

Evite credenciais no arquivo de valores e na linha de comando do Helm. Limite os Secrets importados via `envFrom` a variáveis de confiança. As opções da plataforma que controlam portas, réplicas, caminhos do diário e acesso administrativo devem ser ajustadas no chart. Após trocar um Secret consumido como variável de ambiente, programe a reinicialização das réplicas para atualizar os valores.

## Revisar e instalar com Helm

Use Kubernetes 1.27 ou posterior, Helm 3 e kubectl. Salve as configurações públicas em `valores.yaml`. O nome da release no exemplo é `loja`.

```yaml
image:
  repository: registry.example.org/equipe/loja
  tag: "0.1.0"
existingSecret: loja-runtime
migrationSecret: loja-ddl
settings:
  ARARA_KEYCLOAK_ISSUER: https://id.example.org/realms/comercio
  ARARA_KEYCLOAK_AUDIENCE: loja
  ARARA_KEYCLOAK_CLIENT_ID: loja
```

Rode os comandos na raiz que contém `deploy/`. Confira o YAML e a imagem de todos os recursos. Para múltiplos tenants, crie os schemas e configure, por exemplo, `tenants: "acme:loja_a,bravo:loja_b"` antes dos três passos. A mesma opção `outbox.enabled` controla a tabela da Outbox e o servidor.

```sh
ns=aplicacoes
chart=deploy/helm/arara
helm lint "$chart" --strict -f valores.yaml
helm template loja "$chart" -n "$ns" -f valores.yaml
helm template loja "$chart" -n "$ns" -f valores.yaml --set mode=plan > plano.yaml
helm template loja "$chart" -n "$ns" -f valores.yaml --set mode=migrate > migracao.yaml
```

O chart reserva `mode=plan` e `mode=migrate` para Jobs separados. Mantenha `mode=api` na release permanente. O Job de revisão imprime o SQL.

```sh
kubectl -n "$ns" create -f plano.yaml
kubectl -n "$ns" wait --for=condition=complete job/arara-loja-plan --timeout=16m
kubectl -n "$ns" logs job/arara-loja-plan
```

Após validar o SQL, as permissões, a compatibilidade com a versão anterior e a recuperação do banco, crie o Job de migração. Ele nasce **suspenso**. O comando `patch` inicia o DDL. Mantenha apenas uma execução de migração por banco e schema de cada vez.

```sh
kubectl -n "$ns" create -f migracao.yaml
kubectl -n "$ns" patch job arara-loja-migrate --type=merge -p '{"spec":{"suspend":false}}'
kubectl -n "$ns" wait --for=condition=complete job/arara-loja-migrate --timeout=16m
kubectl -n "$ns" logs job/arara-loja-migrate
```

Os Jobs têm limite de 15 minutos, zero novas tentativas e expiram um dia após o fim. Para repetir antes dessa expiração, use um nome de release distinto em `helm template` para os Jobs e ajuste os comandos de inspeção correspondentes. Nunca reaplique uma migração de resultado incerto sem revisar o estado do banco e o plano. O rollback do Deployment não desfaz o DDL.

Instale a API somente após o sucesso da migração e a conferência dos grants da conta de execução.

```sh
helm upgrade --install loja "$chart" -n "$ns" -f valores.yaml --wait --timeout 5m
kubectl -n "$ns" rollout status deployment/arara-loja
kubectl -n "$ns" port-forward service/arara-loja 3000:3000
```

Em outro terminal, consulte `curl -fsS http://127.0.0.1:3000/health/ready`. A sondagem de prontidão abre uma transação e desfaz em até dois segundos. Falha ou timeout gera HTTP 503. A sondagem de vida consulta `/health/live` sem abrir uma conexão com o banco.

## Instalar sem Helm

Adapte a mesma imagem e os mesmos Secrets em `deploy/kubernetes/plan.yaml`, `migrate.yaml` e `api.yaml`. Use os passos dos Jobs acima, substituindo `plano.yaml` por `deploy/kubernetes/plan.yaml` e `migracao.yaml` por `deploy/kubernetes/migrate.yaml`. O manifesto nativo também exige liberar o Job suspenso. Depois, use `kubectl -n "$ns" apply -f deploy/kubernetes/api.yaml`. Evite aplicar a pasta inteira. Para exportar outro perfil do chart sem depender de Helm no cluster, use `helm template` em CI para cada modo.

## Gateway, gRPC e mensageria

O exemplo seguinte complementa `valores.yaml`. Mescle as chaves de `settings` em um único mapa. A rota do Gateway exige o papel de cliente `estoque:read`. Os clientes do gRPC precisam confiar no certificado do endereço de serviço e enviar o token para a operação de consulta protegida.

```yaml
settings:
  ARARA_ADMIN: "1"
  ARARA_SERVICES: estoque=https://estoque.example.org
  ARARA_GATEWAY_ROUTES: '[{"prefix":"/gateway/estoque","service":"estoque","methods":["GET"],"role":"estoque:read"}]'
  ARARA_DURABLE_BACKEND: kafka
  ARARA_DURABLE_PREFIX: loja-prod
  ARARA_DURABLE_GROUPS: estoque,auditoria
  ARARA_KAFKA_BROKERS: kafka-1.example.org:9093,kafka-2.example.org:9093
  ARARA_KAFKA_TLS: "1"
outbox:
  enabled: true
grpc:
  enabled: true
  tlsSecret: loja-grpc-tls
```

- **Kafka** usa TLS por padrão. Para SASL/SCRAM-SHA-512, forneça `ARARA_KAFKA_USERNAME` e `ARARA_KAFKA_PASSWORD` juntos no Secret de execução. Confira os tópicos, a retenção e as permissões dos consumidores.
- **RabbitMQ** usa `ARARA_DURABLE_BACKEND: rabbitmq`. Remova as opções do Kafka e informe `ARARA_RABBITMQ_URL` com AMQPS no Secret da API. Compartilhe prefixo e grupos entre as réplicas. Use prefixos distintos por ambiente.
- **Outbox** exige um backend de mensageria configurado no comando `serve`. Aplique primeiro o plano da Outbox. O consumidor precisa aceitar a possibilidade de entrega repetida, inclusive após um reinício.
- **gRPC** usa a porta 50051 do Service interno e um Secret TLS montado em `/etc/arara/grpc`. Defina `ARARA_GRPC_TOKEN` no Secret da API. A exposição de gRPC a outros clusters requer gerenciamento de acesso e configuração de HTTP/2 no ponto de entrada.
- **Painel** usa [Arara Admin](admin.md) em `/admin` com Keycloak. Para Prometheus, configure o token de coleta no Secret. Não publique essas rotas no Ingress aberto.

## Disponibilidade e isolamento

O perfil padrão cria duas réplicas, um Service ClusterIP na porta 3000 e um PodDisruptionBudget com uma indisponibilidade voluntária permitida. A atualização gradual aceita uma réplica adicional e preserva as existentes até a nova ficar pronta. O encerramento reserva 60 segundos, incluindo cinco segundos antes de SIGTERM. Se trocar a imagem, mantenha `/bin/sleep` ou ajuste o gancho `preStop`.

```yaml
autoscaling:
  enabled: true
  minReplicas: 2
  maxReplicas: 6
  targetCPU: 70
ingress:
  enabled: true
  className: nginx
  host: loja.example.org
  tlsSecret: loja-web-tls
  paths: [/gateway, /produtos]
networkPolicy:
  enabled: true
  allowedNamespaces: [ingress-nginx, operacoes]
```

O HPA precisa das métricas de CPU do cluster. Ajuste requests e limites depois de medir a aplicação e dimensione o pool do banco para os picos de réplicas. O chart omite `spec.replicas` com HPA ativo. O Ingress só encaminha os prefixos configurados e exige um certificado. Verifique a política HTTP para HTTPS e os limites de conexão do controlador. Os tickets de [SSE e WebSocket](realtime.md) dependem de afinidade na conexão inicial. A NetworkPolicy opcional limita a entrada por namespace, depende de um plugin de rede compatível e não restringe a saída. Proteja as APIs com autenticação mesmo na rede interna.

Para uma Saga com diário SQLite, use **uma única réplica**, HPA desativado e um PVC exclusivo com suporte a travas de arquivo. O chart monta o volume em `/var/lib/arara`, define `ARARA_SAGA_PATH`, adota a estratégia `Recreate` e omite o PDB. Garanta escrita pelo UID 10001. Nesse perfil há interrupção durante atualizações. Não compartilhe o arquivo entre processos em réplicas distintas.

```yaml
replicaCount: 1
autoscaling:
  enabled: false
saga:
  existingClaim: loja-diario
```

## Validar localmente

Na raiz do repositório do framework, rode `bash deploy/check.sh` com Helm, Python 3, PyYAML e kubeconform disponíveis no `PATH`. A validação compara os três manifests nativos com o chart, confere os recursos e os Secrets de cada perfil e rejeita combinações incompatíveis. O kubeconform carrega os schemas estritos de Kubernetes 1.32.0. Para outra versão, ajuste `KUBE_VERSION`. Para usar schemas locais, configure `KUBE_SCHEMA_LOCATION` com o padrão de caminhos aceito pelo kubeconform.

Os testes locais usaram Helm 3.18.6 e kubeconform 0.7.0. A verificação dos objetos no cluster de destino, incluindo admission controllers, políticas de rede, portas, permissões, imagens e volumes, permanece uma etapa do ambiente de implantação.
