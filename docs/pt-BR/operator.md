# Arara Operator

[English](../operator.md) · **Português (Brasil)** · [Todos os guias](README.md)

O binário [arara-operator](../../operator) mantém um Deployment e um Service HTTP interno para cada `AraraApplication` no namespace em que roda. A versão 1.0.0 do binário usa a API experimental `arara.dev/v1alpha1`. O recurso declara o estado da aplicação gerada pelo Arara. O operador executa apenas `/usr/local/bin/api serve`. Alterações de banco continuam sob controle do responsável pelas migrações.

## Preparação

Use um namespace existente e dedicado a uma equipe de confiança. Instale a [CRD](../../operator/crd.yaml) uma vez por cluster e uma instância do [controlador](../../operator/operator.yaml) por namespace. Reserve o direito de criar ou editar `AraraApplication` a quem já puder implantar imagens e consumir os Secrets desse namespace. Uma imagem escolhida pelo autor do recurso recebe o Secret de execução. Restrinja registros de imagens e referências a Secrets por política de admissão quando necessário.

O Role permite listar aplicações, escrever no subrecurso `status` e consultar, criar e alterar Deployments e Services. Ele não concede acesso direto a Secrets, Jobs ou exclusão de recursos. O controlador usa a CA e o token projetados na conta `arara-operator`, relê o token por requisição e precisa de saída HTTPS para `kubernetes.default.svc`. O Pod da API usa a conta `default` sem montagem automática de token.

1. Gere e publique a [imagem da aplicação](docker.md) com a feature `platform`. Use a mesma imagem nos Jobs e no recurso de aplicação. Prefira um digest imutável.
2. Provisione `loja-runtime` com as variáveis de ambiente do banco para leitura, DML e consulta de metadados. Para `audit: true`, inclua `ARARA_AUDIT_KEY` com pelo menos 32 bytes aleatórios e mantenha o valor igual em todas as réplicas. Use `loja-ddl` exclusivamente para as credenciais de migração. Os nomes devem ser diferentes.
3. Adapte o [exemplo](../../operator/example.yaml) aos nomes, à imagem e ao realm do ambiente. O nome da aplicação aceita até 57 letras minúsculas, dígitos e hifens, com início e fim alfanuméricos. A URL do emissor exige HTTPS em forma canônica e sem barra final.
4. Execute `plan` e, após aprovar o SQL, `migrate` conforme o [guia de Jobs](kubernetes.md#revisar-e-instalar-com-helm). Mantenha imagem, schemas e tenants consistentes nos dois Jobs e no servidor. Instale a aplicação após verificar os grants de execução. Deixe o operador cuidar dos recursos da API. Uma release Helm da API com o mesmo nome causará conflito.

| Campo de `spec` | Efeito |
| --- | --- |
| `image`, `replicas` | Imagem da API e 1 a 1.000 réplicas, com 2 por padrão |
| `runtimeSecret` | Único Secret importado via `envFrom` pela API |
| `migrationSecret` | Nome reservado para validar a separação. Nunca é lido ou montado pelo operador |
| `databaseFilesSecret` | Secret opcional e distinto montado para leitura em `/etc/arara/db`. Para CA privada do PostgreSQL ou arquivos Oracle Net, ajuste `ARARA_POSTGRES_CA` ou `TNS_ADMIN` no Secret de execução |
| `keycloak.issuer`, `keycloak.audience`, `keycloak.clientId` | Configuração pública do Keycloak. O modo sem autenticação permanece desabilitado |
| `audit`, `eventStore` | Controlam `ARARA_AUDIT` e `ARARA_EVENT_STORE`. Desabilitados por padrão. Refaça o plano e a migração antes de habilitar tabelas novas |
| `portal`, `graphql` | Ativam `/portal` e `POST /graphql`. Ambos ficam desabilitados por padrão. O portal oferece os contratos a quem puder acessá-lo |

Para renderizar os Jobs que correspondem ao exemplo, ajuste o arquivo de valores do Helm. Substitua o caminho do registro pelo mesmo endereço usado em `spec.image`.

```yaml
image:
  repository: registry.example.org/equipe/loja
  tag: "1.0.0"
existingSecret: loja-runtime
migrationSecret: loja-ddl
audit:
  enabled: true
eventStore:
  enabled: true
```

## Instalação e verificação

Na raiz do repositório, substitua o registro de exemplo em `operator/operator.yaml` e na variável `image` pelo destino autorizado. Confira o contexto do kubectl antes de instalar. A conta de instalação da CRD precisa de permissão no cluster.

```sh
ns=aplicacoes
image=registry.example.org/equipe/arara-operator:1.0.0
docker build -t "$image" operator
docker push "$image"
kubectl apply -f operator/crd.yaml
kubectl wait --for=condition=Established crd/araraapplications.arara.dev --timeout=90s
kubectl -n "$ns" apply -f operator/operator.yaml
kubectl -n "$ns" rollout status deployment/operator-arara --timeout=3m
kubectl -n "$ns" apply --dry-run=server -f operator/example.yaml
kubectl -n "$ns" apply -f operator/example.yaml
kubectl -n "$ns" wait --for=condition=Ready araraapp/loja --timeout=10m
kubectl -n "$ns" get araraapp/loja
kubectl -n "$ns" port-forward service/arara-loja 3000:3000
```

Em outro terminal, execute `curl -fsS http://127.0.0.1:3000/health/ready`. Para acompanhar atualizações, confira se `status.observedGeneration` corresponde a `metadata.generation` e se a condição `Ready` está verdadeira para essa geração. A prontidão exige que o Deployment tenha observado a revisão atual e que todas as réplicas desejadas estejam atualizadas, prontas e disponíveis.

## Reconciliação e diagnóstico

O controlador pagina a lista em grupos de 100 aplicações. Aguarda dez segundos após cada varredura. Falhas de listagem ampliam a espera até dois minutos. Cada ciclo verifica o vínculo por `ownerReferences` dos dois recursos antes de escrever. O seletor também contém o UID da aplicação. Um objeto órfão, de uma release Helm ou de uma aplicação anterior com o mesmo nome gera `OwnershipConflict`. O operador não assume esses objetos.

O controlador recria recursos ausentes e corrige campos gerenciados, como imagem, argumentos, réplicas, sondas e portas. Ele preserva o IP atribuído ao Service e anotações de rollout. Um JSON Patch condiciona cada alteração ao UID e ao `resourceVersion` lidos. Mudanças concorrentes são reavaliadas no ciclo seguinte. Evite HPA e outros controladores que escrevam nas réplicas ou substituam a lista de contêineres do template.

| Estado ou motivo | Como investigar |
| --- | --- |
| `Progressing` | Examine `kubectl describe deployment arara-loja` e os eventos do Pod no namespace da aplicação |
| `ProgressDeadlineExceeded` | Verifique acesso à imagem, disponibilidade do banco, migrações, chaves e probes |
| `OwnershipConflict` ou `ImmutableSelector` | Inspecione o UID do proprietário e os seletores. Escolha um nome livre ou resolva a colisão com o proprietário |
| `InvalidSpec` | Confira a imagem, os Secrets distintos e os dados públicos do Keycloak |
| `ApiError403`, `ApiError409` ou `ApiError422` | Verifique RBAC, alterações concorrentes e políticas de admissão. Os logs omitem os corpos de erro da API |

Para atualizar a aplicação, altere o recurso e reaplique. Ao trocar valores de um Secret consumido como ambiente, execute `kubectl -n "$ns" rollout restart deployment/arara-loja`. Para retirar a aplicação, `kubectl -n "$ns" delete araraapp loja` inicia a coleta dos recursos dependentes pelo Kubernetes. Secrets e dados do banco permanecem externos. Não remova a CRD enquanto houver aplicações de outros namespaces.

## Testes locais

O pacote possui workspace e lockfile próprios. O teste de integração simula a API Kubernetes em TCP local e verifica paginação, criação, idempotência, disponibilidade, correção de alterações, concorrência, exclusão e conflitos de proprietário. Ele não requer kubeconfig. Para validar também os recursos gerados com `kubeconform`, forneça um diretório local com `deployment-apps-v1.json` e `service-v1.json` no formato standalone strict.

```sh
cd operator
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
KUBE_SCHEMA_DIR=/caminho/schemas cargo test --locked validate_children -- --ignored
```

A simulação não executa políticas de admissão, agendamento, coleta de dependentes nem autenticação TLS de um cluster. Valide a instalação no ambiente de destino seguindo os passos acima.
