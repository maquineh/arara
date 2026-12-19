//! OpenAPI 3.0 e Swagger UI local para as APIs CRUD.
//!
//! O argumento `protected` documenta as permissões. As rotas de dados devem
//! aplicar o controle de acesso independentemente da documentação.

use axum::{
    Router,
    body::Bytes,
    http::header,
    response::{Html, IntoResponse},
    routing::{MethodRouter, get},
};
use flate2::read::GzDecoder;
use serde_json::{Map, Value, json};
use std::io::Read;

/// Recurso com nome de modelo único (ex. `Produto`) e rota de coleção (ex. `/produtos`).
#[derive(Debug, Clone, Copy)]
pub struct Resource {
    pub name: &'static str,
    pub path: &'static str,
    /// Campos de entrada obrigatórios. O identificador é gerado pelo banco.
    pub fields: &'static [Field],
}

#[derive(Debug, Clone, Copy)]
pub struct Field {
    pub name: &'static str,
    pub kind: Kind,
}

/// Limites inclusivos. Comprimentos de texto são contados em caracteres.
#[derive(Debug, Clone, Copy)]
pub enum Kind {
    Text { min: usize, max: usize, email: bool },
    Integer { min: i64, max: i64 },
    Boolean,
}

impl Kind {
    fn schema(self) -> Value {
        match self {
            Self::Text { min, max, email } => {
                let mut value = json!({
                    "type":"string","minLength":min,"maxLength":max,
                    "description":"Informe texto não vazio, sem caracteres NUL."
                });
                if email {
                    value["format"] = json!("email");
                }
                value
            }
            Self::Integer { min, max } => json!({
                "type":"integer","format":"int64","minimum":min,"maximum":max,
                "example": 0_i64.max(min).min(max)
            }),
            Self::Boolean => json!({"type":"boolean"}),
        }
    }
}

fn reference(name: &str) -> Value {
    json!({"$ref":format!("#/components/schemas/{name}")})
}

fn id_schema() -> Value {
    json!({"type":"integer","format":"int64","minimum":1})
}

fn add_schemas(schemas: &mut Value, resource: &Resource) {
    let Resource { name, fields, .. } = *resource;
    let mut properties: Map<String, Value> = fields
        .iter()
        .map(|field| (field.name.to_owned(), field.kind.schema()))
        .collect();
    let mut required: Vec<_> = fields.iter().map(|field| field.name).collect();
    schemas[format!("{name}.Input")] = json!({
        "type":"object","additionalProperties":false,"required":required,"properties":properties
    });
    properties.insert("id".into(), id_schema());
    required.push("id");
    schemas[name] = json!({
        "type":"object","additionalProperties":false,"required":required,"properties":properties
    });
    schemas[format!("{name}.Page")] = json!({
        "type":"object","required":["items","page","per_page","total","total_pages"],
        "properties":{
            "items":{"type":"array","items":reference(name)},
            "page":{"type":"integer","minimum":1,"maximum":u32::MAX},
            "per_page":{"type":"integer","minimum":1,"maximum":100},
            "total":{"type":"integer","minimum":0},
            "total_pages":{"type":"integer","minimum":0}
        }
    });
}

fn response(description: &str, schema: &str) -> Value {
    json!({"description":description,"content":{"application/json":{"schema":reference(schema)}}})
}

#[derive(Clone, Copy)]
enum Action {
    List,
    Get,
    Create,
    Update,
    Delete,
}

fn operation(resource: &Resource, action: Action, protected: bool) -> Value {
    use Action::*;
    let (prefix, summary, permission) = match action {
        List => ("list", "Listar", "read"),
        Get => ("get", "Consultar", "read"),
        Create => ("create", "Criar", "write"),
        Update => ("update", "Substituir", "write"),
        Delete => ("delete", "Excluir", "delete"),
    };
    let name = resource.name;
    let mut op = json!({
        "operationId": format!("{prefix}{name}"),"tags":[name],"summary":summary,
        "responses":{
            "400": response("Parâmetros ou JSON malformados","Arara.Error"),
            "422": response("Dados inválidos","Arara.Error"),
            "500": response("Falha de persistência","Arara.Error")
        }
    });
    if matches!(action, Get | Update | Delete) {
        op["parameters"] = json!([{
            "in":"path","name":"id","required":true,"schema":id_schema()
        }]);
        op["responses"]["404"] = response("Registro não encontrado", "Arara.Error");
    }
    if matches!(action, Create | Update) {
        op["requestBody"] = json!({
            "required":true,"content":{"application/json":{"schema":reference(&format!("{name}.Input"))}}
        });
        op["responses"]["413"] = json!({"description":"Corpo acima do limite"});
        op["responses"]["415"] = response("Envie application/json", "Arara.Error");
    }
    if matches!(action, Create | Update | Delete) {
        op["responses"]["409"] = response("Conflito de integridade", "Arara.Error");
    }
    match action {
        List => {
            op["parameters"] = json!([
                {"in":"query","name":"page","schema":{"type":"integer","minimum":1,"maximum":u32::MAX,"default":1}},
                {"in":"query","name":"per_page","schema":{"type":"integer","minimum":1,"maximum":100,"default":20}}
            ]);
            op["responses"]["200"] = response("Página de resultados", &format!("{name}.Page"));
        }
        Get | Update => op["responses"]["200"] = response("Registro", name),
        Create => op["responses"]["201"] = response("Registro criado", name),
        Delete => op["responses"]["204"] = json!({"description":"Registro excluído"}),
    }
    if matches!(action, List | Get) {
        op["responses"]["200"]["headers"] = json!({
            "X-Arara-Cache": {
                "description":"Resultado da consulta ao cache Redis",
                "schema":{"type":"string","enum":["HIT","MISS","BYPASS"]}
            }
        });
    }
    if protected {
        let role = format!("{}:{permission}", resource.path.trim_start_matches('/'));
        op["description"] = json!(format!("Requer o papel de cliente `{role}` no Keycloak."));
        op["x-keycloak-role"] = json!(role);
        op["security"] = json!([{"bearerAuth":[]}]);
        op["responses"]["401"] = response("Token ausente ou inválido", "Arara.Error");
        op["responses"]["403"] = response("Permissão insuficiente", "Arara.Error");
        op["responses"]["503"] = response("Chaves do emissor indisponíveis", "Arara.Error");
    }
    op
}

/// Gera o contrato em memória, inclusive para exportação fora de um servidor.
pub fn document(title: &str, resources: &[Resource], protected: bool) -> Value {
    let mut doc = json!({
        "openapi":"3.0.3","info":{"title":title,"version":env!("CARGO_PKG_VERSION")},
        "paths":{},"components":{"schemas":{
            "Arara.Error":{
                "type":"object","required":["erro"],"properties":{
                    "erro":{"type":"string"},
                    "campos":{"type":"object","additionalProperties":{"type":"array","items":{"type":"string"}}}
                }
            }
        }}
    });
    if protected {
        doc["components"]["securitySchemes"] = json!({
            "bearerAuth":{"type":"http","scheme":"bearer","bearerFormat":"JWT",
                          "description":"Cole o access token do Keycloak sem o prefixo Bearer."}
        });
    }
    for r in resources {
        add_schemas(&mut doc["components"]["schemas"], r);
        let op = |action| operation(r, action, protected);
        doc["paths"][r.path] = json!({"get":op(Action::List),"post":op(Action::Create)});
        doc["paths"][format!("{}/{{id}}", r.path)] = json!({
            "get":op(Action::Get),"put":op(Action::Update),"delete":op(Action::Delete)
        });
    }
    doc
}

// Descompacte os recursos locais uma vez ao montar o roteador. A camada
// de compressão do App negocia o transporte com cada cliente HTTP.
fn unpack(data: &[u8]) -> Bytes {
    let mut buf = Vec::new();
    GzDecoder::new(data)
        .read_to_end(&mut buf)
        .expect("arquivo Swagger UI incorporado inválido");
    Bytes::from(buf)
}

fn asset(mime: &'static str, bytes: Bytes) -> MethodRouter {
    get(move || {
        let body = bytes.clone();
        async move {
            (
                [
                    (header::CONTENT_TYPE, mime),
                    (header::CACHE_CONTROL, "no-cache"),
                ],
                body,
            )
        }
    })
}

async fn ui() -> impl IntoResponse {
    (
        [
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'",
            ),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        Html(include_str!("swagger/index.html")),
    )
}

/// Sirva na raiz com `App::merge`. Expõe `/docs` e `/openapi.json`.
/// O roteador só registra a documentação, sem interferir nas rotas da API.
pub fn router(title: &str, resources: &[Resource], protected: bool) -> Router {
    serve(document(title, resources, protected))
}

#[cfg(feature = "crud")]
pub(crate) fn crud_router(
    title: &str,
    resources: &[Resource],
    protected: bool,
    tenants: bool,
    limited: bool,
) -> Router {
    serve(crud_document(title, resources, protected, tenants, limited))
}

/// Contrato do serviço gerado, incluindo tickets, SSE, WebSocket e cotas.
#[cfg(feature = "crud")]
pub fn crud_document(
    title: &str,
    resources: &[Resource],
    protected: bool,
    tenants: bool,
    limited: bool,
) -> Value {
    let mut spec = document(title, resources, protected);
    for resource in resources {
        let path = resource.path;
        let parameters = json!({"name":"X-Tenant-ID","in":"header","required":true,
            "description":"Identificador autorizado pelo papel de cliente tenant:<id>.",
            "schema":{"type":"string","maxLength":63}});
        let mut ticket = operation(resource, Action::List, protected);
        ticket.as_object_mut().unwrap().remove("parameters");
        ticket["operationId"] = json!(format!("ticket{}", resource.name));
        ticket["summary"] = json!("Emitir ticket de uso único para SSE ou WebSocket");
        ticket["responses"]["200"] = json!({"description":"Ticket local válido por até 30 segundos",
            "content":{"application/json":{"schema":{"type":"object","required":["ticket","expires_in"],
            "properties":{"ticket":{"type":"string"},"expires_in":{"type":"integer","maximum":30}}}}}});
        let mut stream = operation(resource, Action::List, protected);
        stream.as_object_mut().unwrap().remove("parameters");
        stream["operationId"] = json!(format!("events{}", resource.name));
        stream["summary"] = json!("Assinar eventos de gravação via SSE");
        stream["responses"]["200"] = json!({"description":"Fluxo de eventos de invalidação",
            "content":{"text/event-stream":{"schema":{"type":"string"}}}});
        stream["x-websocket"] = json!(format!("{path}/ws"));
        let ticket_path = format!("{path}/stream-ticket");
        let events_path = format!("{path}/events");
        spec["paths"][&ticket_path] = json!({"post":ticket});
        spec["paths"][&events_path] = json!({"get":stream});
        for route in [
            path.to_owned(),
            format!("{path}/{{id}}"),
            ticket_path,
            events_path,
        ] {
            for op in spec["paths"][&route].as_object_mut().unwrap().values_mut() {
                if tenants {
                    if op.get("parameters").is_none() {
                        op["parameters"] = json!([]);
                    }
                    op["parameters"]
                        .as_array_mut()
                        .unwrap()
                        .push(parameters.clone());
                }
                if limited {
                    op["responses"]["429"] =
                        response("Cota esgotada. Consulte Retry-After", "Arara.Error");
                    op["responses"]["503"] =
                        response("Serviço de autorização ou cota indisponível", "Arara.Error");
                }
            }
        }
    }
    spec
}

fn serve(spec: Value) -> Router {
    Router::new()
        .route(
            "/openapi.json",
            asset("application/json", Bytes::from(spec.to_string())),
        )
        .route("/docs", get(ui))
        .route("/docs/", get(ui))
        .route(
            "/docs/init.js",
            asset(
                "text/javascript",
                Bytes::from_static(include_bytes!("swagger/init.js")),
            ),
        )
        .route(
            "/docs/swagger-ui.css",
            asset(
                "text/css",
                unpack(include_bytes!("swagger/swagger-ui.css.gz")),
            ),
        )
        .route(
            "/docs/swagger-ui-bundle.js",
            asset(
                "text/javascript",
                unpack(include_bytes!("swagger/swagger-ui-bundle.js.gz")),
            ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt;

    const CLIENT: Resource = Resource {
        name: "Cliente",
        path: "/clientes",
        fields: &[
            Field {
                name: "email",
                kind: Kind::Text {
                    min: 3,
                    max: 160,
                    email: true,
                },
            },
            Field {
                name: "idade",
                kind: Kind::Integer { min: 18, max: 120 },
            },
            Field {
                name: "ativo",
                kind: Kind::Boolean,
            },
        ],
    };

    #[cfg(feature = "crud")]
    #[test]
    fn generated_contract_advertises_scopes_and_streams() {
        let doc = crud_document("loja", &[CLIENT], true, true, true);
        let ops = &doc["paths"];
        let ticket = &ops["/clientes/stream-ticket"]["post"];
        assert_eq!(ticket["x-keycloak-role"], "clientes:read");
        assert_eq!(ticket["parameters"][0]["name"], "X-Tenant-ID");
        assert_eq!(ticket["parameters"][0]["required"], true);
        assert!(ticket["responses"].get("429").is_some());
        assert_eq!(
            ops["/clientes/events"]["get"]["x-websocket"],
            "/clientes/ws"
        );
        let disabled = crud_document("loja", &[CLIENT], false, false, false);
        assert!(
            disabled["paths"]["/clientes/events"]["get"]
                .get("parameters")
                .is_none()
        );
    }

    #[test]
    fn dto_and_output_match_crud() {
        let data = document("Loja", &[CLIENT], false);
        assert!(data["components"].get("securitySchemes").is_none());
        let schemas = &data["components"]["schemas"];
        let input = &schemas["Cliente.Input"];
        assert_eq!(input["additionalProperties"], false);
        assert_eq!(input["required"], json!(["email", "idade", "ativo"]));
        let props = &input["properties"];
        assert!(props.get("id").is_none());
        assert_eq!(props["email"]["format"], "email");
        assert_eq!(props["email"]["minLength"], 3);
        assert_eq!(props["email"]["maxLength"], 160);
        assert_eq!(props["idade"]["minimum"], 18);
        assert_eq!(props["idade"]["maximum"], 120);
        assert_eq!(props["ativo"]["type"], "boolean");
        assert_eq!(schemas["Cliente"]["properties"]["id"], id_schema());
        assert_eq!(
            schemas["Cliente.Page"]["properties"]["items"]["items"],
            reference("Cliente")
        );
        let list = &data["paths"]["/clientes"]["get"];
        assert!(list.get("security").is_none());
        assert!(list["responses"].get("401").is_none());
        assert_eq!(list["parameters"][1]["schema"]["default"], 20);
        assert_eq!(list["parameters"][1]["schema"]["maximum"], 100);
        assert_eq!(
            list["responses"]["200"]["headers"]["X-Arara-Cache"]["schema"]["enum"],
            json!(["HIT", "MISS", "BYPASS"])
        );
    }

    #[test]
    fn keycloak_roles_are_scoped_to_operations() {
        let data = document("Loja", &[CLIENT], true);
        assert_eq!(
            data["components"]["securitySchemes"]["bearerAuth"]["scheme"],
            "bearer"
        );
        let paths = &data["paths"];
        for (path, method, role, success) in [
            ("/clientes", "get", "clientes:read", "200"),
            ("/clientes", "post", "clientes:write", "201"),
            ("/clientes/{id}", "get", "clientes:read", "200"),
            ("/clientes/{id}", "put", "clientes:write", "200"),
            ("/clientes/{id}", "delete", "clientes:delete", "204"),
        ] {
            let op = &paths[path][method];
            assert_eq!(op["x-keycloak-role"], role);
            assert_eq!(op["security"], json!([{"bearerAuth":[]}]));
            for code in [success, "401", "403", "503"] {
                assert!(op["responses"][code].is_object());
            }
            if matches!(method, "post" | "put") {
                assert_eq!(
                    op["requestBody"]["content"]["application/json"]["schema"],
                    reference("Cliente.Input")
                );
                assert!(op["responses"]["422"].is_object());
            }
        }
        assert!(
            paths["/clientes/{id}"]["delete"]["responses"]["204"]
                .get("content")
                .is_none()
        );
    }

    #[tokio::test]
    async fn local_ui_loads_only_its_own_specification() {
        let app = crate::App::new()
            .merge(router("Loja", &[CLIENT], true))
            .into_router();
        for (path, mime, needle) in [
            ("/docs", "text/html; charset=utf-8", "/docs/init.js"),
            ("/docs/", "text/html; charset=utf-8", "/docs/swagger-ui.css"),
            ("/docs/init.js", "text/javascript", "/openapi.json"),
            ("/docs/swagger-ui.css", "text/css", ".swagger-ui"),
            (
                "/docs/swagger-ui-bundle.js",
                "text/javascript",
                "SwaggerUIBundle",
            ),
            ("/openapi.json", "application/json", "Cliente.Input"),
        ] {
            let req = Request::builder().uri(path).body(Body::empty()).unwrap();
            let res = app.clone().oneshot(req).await.unwrap();
            assert_eq!(res.status(), 200);
            assert_eq!(res.headers()[header::CONTENT_TYPE], mime);
            let bytes = to_bytes(res.into_body(), 2 * 1024 * 1024).await.unwrap();
            let body = std::str::from_utf8(&bytes).unwrap();
            assert!(body.contains(needle));
            if path == "/docs/init.js" {
                assert!(body.contains("validatorUrl: null"));
                assert!(body.contains("queryConfigEnabled: false"));
                assert!(body.contains("persistAuthorization: false"));
            }
        }
    }
}
