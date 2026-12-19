# Service Mesh e mTLS

[English](../mesh.md) · **Português (Brasil)** · [Todos os guias](README.md)

O Arara oferece três integrações independentes. Você pode testar mTLS em HTTP e gRPC no computador local antes de instalar a aplicação em um cluster com Istio.

| Conexão | Onde configurar | Identidade verificada |
| --- | --- | --- |
| API Gateway ou Discovery para um catálogo HTTPS | `ARARA_MTLS_CA`, `ARARA_MTLS_CERT` e `ARARA_MTLS_KEY` | O Arara valida o certificado e o nome do servidor. O serviço de destino deve exigir e validar o certificado apresentado pelo Arara |
| Cliente para o [servidor gRPC](grpc.md) | `ARARA_GRPC_CERT`, `ARARA_GRPC_KEY` e `ARARA_GRPC_CLIENT_CA` | O Tonic exige uma cadeia de cliente confiável, inclusive para `Health/Check`. As operações protegidas exigem também o Bearer |
| Aplicações no cluster | `mesh.enabled` no [chart Helm](../../deploy/helm/arara) | O sidecar do Istio autentica o outro workload e aplica uma lista de identidades permitidas por porta |

O mTLS autentica a outra ponta da conexão. Mantenha a autorização de usuário, tenant e operação no Keycloak e nos handlers. O servidor HTTP da aplicação continua escutando HTTP na porta 3000. No perfil Istio, o tráfego entre proxies usa o mTLS da malha. Para conexões externas, configure TLS no controlador de entrada.

## Cliente HTTPS do catálogo

Monte os arquivos PEM somente para leitura e configure os caminhos no processo. O exemplo pressupõe um serviço `catalogo` que oferece `GET /produtos/1` e `GET /produtos/2`.

```sh
export ARARA_SERVICES=catalogo=https://catalogo.example.org
export ARARA_MTLS_CA=/etc/arara/discovery/ca.crt
export ARARA_MTLS_CERT=/etc/arara/discovery/tls.crt
export ARARA_MTLS_KEY=/etc/arara/discovery/tls.key
cargo run --locked --no-default-features --features gateway --example mtls
```

O [exemplo](../../examples/mtls.rs) faz a primeira consulta por `Discovery::get`. A segunda passa por uma rota do [gateway](gateway.md) chamada em memória. Ambas acessam o catálogo real com o mesmo cliente. Uma falha de transporte no gateway devolve 502.

- Informe as três variáveis juntas. `Discovery::from_env()` precisa de `ARARA_SERVICES` ou `ARARA_DISCOVERY_URL` para criar o catálogo.
- A identidade é compartilhada pelos destinos deste catálogo. O cliente aceita somente HTTPS e confia nas autoridades indicadas em `ARARA_MTLS_CA`. Use instâncias distintas de `Discovery::with_mtls` para domínios de confiança diferentes e limite a escrita no registro de serviços.
- Proteja a chave privada e confirme o nome DNS ou IP no certificado do servidor. Depois de trocar os arquivos, reinicie as réplicas de forma gradual. Para gRPC, use a CA de clientes específica descrita no [guia do servidor](grpc.md).

O [teste local](../../tests/http_mtls.py) cria CAs e certificados temporários com OpenSSL e um catálogo HTTPS em loopback. Confere o certificado apresentado nas duas leituras e rejeita sete cenários de configuração ou confiança inválida. Execute na raiz do framework com Python 3 e OpenSSL.

```sh
cargo build --locked --no-default-features --features gateway --example mtls
python3 tests/http_mtls.py "${CARGO_TARGET_DIR:-target}/debug/examples/mtls"
```

## Istio com sidecar

O chart exige um cluster com o Istio já instalado em modo sidecar, injeção habilitada no namespace e os recursos `security.istio.io/v1` disponíveis. Use uma ServiceAccount existente, exclusiva da API e sem permissões desnecessárias. A conta da aplicação tem a montagem automática do token Kubernetes desativada. Verifique com o administrador do cluster os tokens projetados pelo injetor para o proxy, a compatibilidade do CNI e as políticas de admissão.

Salve o bloco a seguir em `malha.yaml` e ajuste as identidades de origem. O exemplo usa o domínio de confiança `cluster.local`. O nome da conta de destino é `loja-api`.

```yaml
mesh:
  enabled: true
  serviceAccount: loja-api
  allowedPrincipals:
    - cluster.local/ns/comercio/sa/checkout
    - cluster.local/ns/operacoes/sa/observador
networkPolicy:
  enabled: true
  allowedNamespaces: [comercio, operacoes]
```

O chart gera dois recursos com o mesmo seletor do Deployment da API.

- [PeerAuthentication](https://istio.io/latest/docs/reference/config/security/peer_authentication/) exige `STRICT` para as conexões que chegam ao proxy da API. Verifique se o [Auto mTLS](https://istio.io/latest/docs/ops/configuration/traffic-management/tls-configuration/) está ativo e se nenhuma regra de destino desativa o mTLS.
- [AuthorizationPolicy](https://istio.io/latest/docs/reference/config/security/authorization-policy/) permite que os principais explicitamente listados alcancem 3000 e, com `grpc.enabled`, 50051. Use identidades completas, sem curingas. Revise outras políticas aplicáveis no namespace e na raiz da malha, pois outras regras `ALLOW` podem ampliar o acesso. Para um Ingress, inclua o controlador na malha e autorize sua identidade e seu namespace.

O Deployment solicita [injeção do proxy](https://istio.io/latest/docs/setup/additional-setup/sidecar-injection/) e [reescrita das probes](https://istio.io/latest/docs/ops/configuration/mesh/app-health-check/). Antes de iniciar a API, o contêiner `verify-istio` confere se o injetor preencheu a anotação `sidecar.istio.io/status`. Essa proteção contra uma injeção ausente exige `/bin/sh` na imagem. Valide também a presença e a prontidão real do proxy. Em um namespace com injeção desabilitada o contêiner impedirá o início da API.

Os Jobs `plan` e `migrate` solicitam `sidecar.istio.io/inject=false` e usam somente a conexão DDL e arquivos do banco. Garanta que esse caminho possa chegar ao banco com TLS. Se seu ambiente exigir que Jobs participem da malha, adapte os Jobs e o ciclo de encerramento do sidecar antes de instalar.

### Adicionar mTLS da aplicação

As opções abaixo são independentes de `mesh.enabled`. Mescle apenas as integrações necessárias em `valores.yaml`. Provisione os Secrets no mesmo namespace. As chaves privadas ficam fora do arquivo de valores.

```yaml
grpc:
  enabled: true
  tlsSecret: loja-grpc
  clientCaSecret: loja-clientes
discovery:
  tlsSecret: loja-catalogo
settings:
  ARARA_SERVICES: catalogo=https://catalogo.example.org
```

O Secret `loja-grpc` contém `tls.crt` e `tls.key` do servidor. O Secret `loja-clientes` fornece `ca.crt` para validar certificados dos clientes gRPC. Informe `ARARA_GRPC_TOKEN` no Secret de execução. A porta gRPC usa [`appProtocol: tcp`](https://istio.io/latest/docs/ops/configuration/traffic-management/protocol-selection/) quando a malha está ativa. Assim, os proxies transportam o TLS da aplicação como um fluxo opaco. A política da malha vê a porta e o principal, enquanto os métodos são protegidos no servidor.

O Secret `loja-catalogo` contém `ca.crt` da autoridade do catálogo, `tls.crt` e `tls.key` do Arara como cliente. Todos são montados em `/etc/arara/discovery`.

### Conferir antes e depois da instalação

Use o arquivo `valores.yaml` preparado no [roteiro de implantação](kubernetes.md). A primeira verificação é local. Para o exemplo, a release chama-se `loja` e o namespace é `aplicacoes`.

```sh
helm template loja deploy/helm/arara -n aplicacoes -f valores.yaml -f malha.yaml > api-malha.yaml
istioctl validate -f api-malha.yaml
istioctl analyze --use-kube=false --failure-threshold Error api-malha.yaml
```

Confira o destino de `kubectl`. Use também `-f malha.yaml` nas etapas de planejamento, migração e instalação do [roteiro Helm](kubernetes.md). Depois da instalação, verifique o proxy e as políticas efetivas.

```sh
kubectl -n aplicacoes get pods -l app.kubernetes.io/instance=loja
kubectl -n aplicacoes get peerauthentication,authorizationpolicy arara-loja
istioctl proxy-status
```

A partir de um Pod de teste com sidecar e a identidade autorizada, consulte `http://arara-loja.aplicacoes.svc:3000/health/live` e confirme HTTP 200. Repita com uma conta de teste que não conste na lista e confirme a recusa. Em uma aplicação com o servidor gRPC habilitado, teste ainda o certificado de cliente e o Bearer. A validação local dos arquivos não verifica injeção, certificados emitidos pela malha, políticas existentes ou conectividade entre Pods.
