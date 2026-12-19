{{- define "arara.name" -}}
arara-{{ .Release.Name }}
{{- end }}

{{- define "arara.labels" -}}
app.kubernetes.io/name: arara
app.kubernetes.io/instance: {{ .Release.Name | quote }}
app.kubernetes.io/component: {{ .Values.mode | quote }}
{{- end }}

{{- define "arara.image" -}}
{{- if .Values.image.digest -}}
{{ printf "%s@%s" .Values.image.repository .Values.image.digest | quote }}
{{- else -}}
{{ printf "%s:%s" .Values.image.repository .Values.image.tag | quote }}
{{- end -}}
{{- end }}

{{- define "arara.validate" -}}
{{- if eq .Values.existingSecret .Values.migrationSecret -}}
{{ fail "existingSecret e migrationSecret devem ser diferentes" }}
{{- end -}}
{{- if gt (int .Values.autoscaling.minReplicas) (int .Values.autoscaling.maxReplicas) -}}
{{ fail "minReplicas não pode ultrapassar maxReplicas" }}
{{- end -}}
{{- if and .Values.saga.existingClaim .Values.saga.sql -}}
{{ fail "o diário da Saga exige escolher sql ou existingClaim" }}
{{- end -}}
{{- if and .Values.saga.schema (not .Values.saga.sql) -}}
{{ fail "saga.schema exige saga.sql" }}
{{- end -}}
{{- if and .Values.grpc.clientCaSecret (not .Values.grpc.enabled) -}}
{{ fail "grpc.clientCaSecret exige grpc.enabled" }}
{{- end -}}
{{- if and .Values.mesh.enabled (or (not .Values.mesh.serviceAccount) (empty .Values.mesh.allowedPrincipals)) -}}
{{ fail "Istio exige mesh.serviceAccount e ao menos uma identidade em mesh.allowedPrincipals" }}
{{- end -}}
{{- if and (eq .Values.settings.ARARA_ADMIN_CLUSTER "1") (ne .Values.settings.ARARA_ADMIN "1") -}}
{{ fail "ARARA_ADMIN_CLUSTER=1 exige ARARA_ADMIN=1 e acesso ao Redis no Secret de execução" }}
{{- end -}}
{{- if and .Values.saga.existingClaim (or .Values.autoscaling.enabled (ne (int .Values.replicaCount) 1)) -}}
{{ fail "Saga SQLite exige uma réplica e HPA desativado" }}
{{- end -}}
{{- if and .Values.grpc.enabled (not .Values.grpc.tlsSecret) -}}
{{ fail "gRPC exige grpc.tlsSecret e ARARA_GRPC_TOKEN no Secret de execução" }}
{{- end -}}
{{- if and .Values.ingress.enabled (or (not .Values.ingress.host) (not .Values.ingress.className) (not .Values.ingress.tlsSecret)) -}}
{{ fail "Ingress exige host, className e tlsSecret" }}
{{- end -}}
{{- range .Values.ingress.paths -}}
{{- if regexMatch "(?i)^/(admin|metrics|health)(/|$)" . -}}
{{ fail "o Ingress público não deve expor admin, metrics ou health" }}
{{- end -}}
{{- end -}}
{{- if and .Values.networkPolicy.enabled (empty .Values.networkPolicy.allowedNamespaces) -}}
{{ fail "a política de rede exige pelo menos um namespace autorizado" }}
{{- end -}}
{{- end }}

{{- define "arara.pod" -}}
{{- if and (eq .Values.mode "api") .Values.mesh.enabled -}}
serviceAccountName: {{ .Values.mesh.serviceAccount | quote }}
{{ end -}}
automountServiceAccountToken: false
enableServiceLinks: false
terminationGracePeriodSeconds: 60
{{- with .Values.image.pullSecret }}
imagePullSecrets:
  - name: {{ . | quote }}
{{- end }}
securityContext:
  runAsNonRoot: true
  runAsUser: 10001
  runAsGroup: 10001
  fsGroup: 10001
  seccompProfile:
    type: RuntimeDefault
volumes:
  - name: tmp
    emptyDir:
      sizeLimit: 64Mi
  {{- with .Values.databaseFilesSecret }}
  - name: db-files
    secret:
      secretName: {{ . | quote }}
      defaultMode: 288
  {{- end }}
  {{- if and (eq .Values.mode "api") .Values.grpc.enabled }}
  - name: grpc-tls
    secret:
      secretName: {{ .Values.grpc.tlsSecret | quote }}
      defaultMode: 288
  {{- end }}
  {{- if and (eq .Values.mode "api") .Values.grpc.clientCaSecret }}
  - name: grpc-client-ca
    secret:
      secretName: {{ .Values.grpc.clientCaSecret | quote }}
      defaultMode: 288
      items:
        - key: ca.crt
          path: ca.crt
  {{- end }}
  {{- if and (eq .Values.mode "api") .Values.discovery.tlsSecret }}
  - name: discovery-tls
    secret:
      secretName: {{ .Values.discovery.tlsSecret | quote }}
      defaultMode: 288
      items:
        - {key: ca.crt, path: ca.crt}
        - {key: tls.crt, path: tls.crt}
        - {key: tls.key, path: tls.key}
  {{- end }}
  {{- if and (eq .Values.mode "api") .Values.saga.existingClaim }}
  - name: saga
    persistentVolumeClaim:
      claimName: {{ .Values.saga.existingClaim | quote }}
  {{- end }}
{{- end }}

{{- define "arara.container" -}}
{{- $api := eq .Values.mode "api" -}}
image: {{ include "arara.image" . }}
imagePullPolicy: {{ .Values.image.pullPolicy }}
securityContext:
  allowPrivilegeEscalation: false
  readOnlyRootFilesystem: true
  capabilities:
    drop: ["ALL"]
resources:{{- toYaml .Values.resources | nindent 2 }}
envFrom:
  - secretRef:
      name: {{ ternary .Values.existingSecret .Values.migrationSecret $api | quote }}
env:
  - name: ARARA_AUDIT
    value: {{ ternary "1" "0" .Values.audit.enabled | quote }}
  - name: ARARA_OUTBOX
    value: {{ ternary "1" "0" .Values.outbox.enabled | quote }}
  - name: ARARA_EVENT_STORE
    value: {{ ternary "1" "0" .Values.eventStore.enabled | quote }}
  - name: ARARA_SAGA_SQL
    value: {{ ternary "1" "0" .Values.saga.sql | quote }}
  {{- with .Values.saga.schema }}
  - name: ARARA_SAGA_SCHEMA
    value: {{ . | quote }}
  {{- end }}
  {{- with .Values.tenants }}
  - name: ARARA_TENANTS
    value: {{ . | quote }}
  {{- end }}
  {{- if $api }}
  - name: ARARA_BIND
    value: "0.0.0.0:3000"
  - name: ARARA_DEV_NO_AUTH
    value: "0"
  {{- range $key, $value := .Values.settings }}
  - name: {{ $key }}
    value: {{ $value | quote }}
  {{- end }}
  {{- if .Values.grpc.enabled }}
  - name: ARARA_GRPC_BIND
    value: "0.0.0.0:50051"
  - name: ARARA_GRPC_CERT
    value: /etc/arara/grpc/tls.crt
  - name: ARARA_GRPC_KEY
    value: /etc/arara/grpc/tls.key
  {{- end }}
  {{- if .Values.grpc.clientCaSecret }}
  - name: ARARA_GRPC_CLIENT_CA
    value: /etc/arara/grpc-client-ca/ca.crt
  {{- end }}
  {{- if .Values.discovery.tlsSecret }}
  - name: ARARA_MTLS_CA
    value: /etc/arara/discovery/ca.crt
  - name: ARARA_MTLS_CERT
    value: /etc/arara/discovery/tls.crt
  - name: ARARA_MTLS_KEY
    value: /etc/arara/discovery/tls.key
  {{- end }}
  {{- if eq .Values.settings.ARARA_ADMIN_CLUSTER "1" }}
  - name: ARARA_INSTANCE_ID
    valueFrom:
      fieldRef:
        fieldPath: metadata.name
  {{- end }}
  {{- if .Values.saga.existingClaim }}
  - name: ARARA_SAGA_PATH
    value: /var/lib/arara/sagas.sqlite
  {{- end }}
  {{- end }}
volumeMounts:
  - name: tmp
    mountPath: /tmp
  {{- if .Values.databaseFilesSecret }}
  - name: db-files
    mountPath: /etc/arara/db
    readOnly: true
  {{- end }}
  {{- if and $api .Values.grpc.enabled }}
  - name: grpc-tls
    mountPath: /etc/arara/grpc
    readOnly: true
  {{- end }}
  {{- if and $api .Values.grpc.clientCaSecret }}
  - name: grpc-client-ca
    mountPath: /etc/arara/grpc-client-ca
    readOnly: true
  {{- end }}
  {{- if and $api .Values.discovery.tlsSecret }}
  - name: discovery-tls
    mountPath: /etc/arara/discovery
    readOnly: true
  {{- end }}
  {{- if and $api .Values.saga.existingClaim }}
  - name: saga
    mountPath: /var/lib/arara
  {{- end }}
{{- end }}
