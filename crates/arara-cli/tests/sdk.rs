//! Testes de contrato da CLI empacotada, sem acesso à rede ou ao banco.
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "arara-sdk-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn sdk(&self, format: &str, input: &str, out: &str, success: bool) -> String {
        fs::write(self.0.join("source"), input).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_arara"))
            .args(["sdk", format, "--input", "source", "--out", out])
            .current_dir(&self.0)
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&result.stderr);
        assert_eq!(
            result.status.code(),
            Some(if success { 0 } else { 1 }),
            "{error}"
        );
        if success {
            fs::read_to_string(self.0.join(out)).unwrap()
        } else {
            error.into_owned()
        }
    }

    fn rejects(&self, format: &str, input: &str) {
        self.sdk(format, input, "no.ts", false);
        assert!(!self.0.join("no.ts").exists());
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn document() -> Value {
    json!({
        "openapi": "3.0.3",
        "components": {"schemas": {
            "Produto.Input": {"type":"object", "required":["nome"], "properties":{
                "nome":{"type":"string"}, "ativo":{"type":"boolean"}, "preco":{"type":"integer"}
            }},
            "Produto.Page":{"type":"object","required":["items"],"properties":{
                "items":{"type":"array","items":{"$ref":"#/components/schemas/Produto.Input"}}
            }}
        }},
        "paths":{
            "/produtos":{
                "get":{"operationId":"listProduto",
                    "parameters":[{"name":"page","in":"query","schema":{"type":"integer"}}],
                    "responses":{"200":{"content":{"application/json":{"schema":{"$ref":"#/components/schemas/Produto.Page"}}}}}},
                "post":{"operationId":"createProduto",
                    "requestBody":{"required":true,"content":{"application/json":{"schema":{"$ref":"#/components/schemas/Produto.Input"}}}},
                    "responses":{"201":{"content":{"application/json":{"schema":{"type":"integer"}}}}}}
            },
            "/produtos/{id}":{
                "parameters":[{"in":"path","name":"id","required":true,"schema":{"type":"integer"}}],
                "delete":{"operationId":"deleteProduto","responses":{"204":{"description":"Excluído"}}}
            }
        }
    })
}

#[test]
fn openapi_resolves_references_generates_types_and_preserves_existing_files() {
    let tmp = Temp::new();
    let input = document().to_string();
    let code = tmp.sdk("openapi", &input, "one.ts", true);
    assert_eq!(code, tmp.sdk("openapi", &input, "two.ts", true));
    assert!(code.contains(r#"["listProduto"](args: { "page"?: number; } = {}"#));
    assert!(code.contains(r#""items": Array<Schemas["Produto.Input"]>"#));
    assert!(code.contains(r#""body": Schemas["Produto.Input"]"#));
    assert!(code.contains(r#"["deleteProduto"](args: { "id": number; }"#));
    assert!(code.contains("Promise<void>"));
    tmp.sdk("graphql", "type Query { ok: Boolean! }", "one.ts", false);
    assert_eq!(fs::read_to_string(tmp.0.join("one.ts")).unwrap(), code);
}

#[test]
fn openapi_rejects_ambiguous_routes_external_references_and_duplicate_methods() {
    let tmp = Temp::new();
    for path in ["//example.com", "/%2e%2e", "/bad\\host", "/missing/{key}"] {
        let mut doc = document();
        let item = doc["paths"]
            .as_object_mut()
            .unwrap()
            .remove("/produtos")
            .unwrap();
        doc["paths"][path] = item;
        tmp.rejects("openapi", &doc.to_string());
    }
    for id in ["then", "__proto__", "createProduto", ""] {
        let mut doc = document();
        doc["paths"]["/produtos"]["get"]["operationId"] = id.into();
        tmp.rejects("openapi", &doc.to_string());
    }
    for reference in ["https://example.org/schema", "#/components/schemas/Other"] {
        let mut doc = document();
        doc["components"]["schemas"]["Produto.Page"]["properties"]["items"]["items"]["$ref"] =
            reference.into();
        tmp.rejects("openapi", &doc.to_string());
    }
    tmp.rejects("openapi", "{");
    tmp.rejects("graphql", &" ".repeat(2 * 1024 * 1024 + 1));
}

#[test]
fn graphql_nested_variables_defaults_custom_roots_and_mutations() {
    let tmp = Temp::new();
    let source = r#"
        schema { query: Read mutation: Write }
        scalar Long
        enum State { DRAFT PUBLISHED }
        input ProductInput { name: String! state: State = DRAFT }
        type Product { id: ID! price: Long! name: String }
        type Page { items: [Product!]! }
        type Read { products(page: Int! = 1): Page product(id: ID!): Product }
        type Write { create(input: ProductInput!): Product! }
    "#;
    let code = tmp.sdk("graphql", source, "g.ts", true);
    assert!(code.contains(r#""state"?: Types["State"] | null"#));
    assert!(code.contains(r#""State": "DRAFT" | "PUBLISHED""#));
    assert!(code.contains(r#""price": string;"#));
    assert!(code.contains(r#"Promise<Types["Page"] | null>"#));
    let mut queries = Vec::new();
    for line in code.lines().filter(|line| line.contains("return execute(")) {
        let text = line
            .split_once(", ")
            .unwrap()
            .1
            .strip_suffix(", args, signal);")
            .unwrap();
        let query: String = serde_json::from_str(text).unwrap();
        async_graphql_parser::parse_query(&query).unwrap();
        queries.push(query);
    }
    assert_eq!(queries.len(), 3);
    assert!(
        queries[0]
            .contains("($page: Int! = 1) { products(page: $page) { items { id price name } } }")
    );
    assert!(queries[1].contains("($id: ID!)"));
    assert!(queries[2].starts_with("mutation Arara_create($input: ProductInput!)"));
}

#[test]
fn graphql_refuses_incomplete_or_recursive_selections() {
    let tmp = Temp::new();
    for input in [
        "type Query { item: Unknown }",
        "type Query { item: Nested } type Nested { next: Nested }",
        "type Query { item: Nested } type Nested { resolve(id: ID!): String }",
        "type Query { item: Int item: Boolean }",
        "type Query { ok: Int } type Subscription { events: [Int] }",
        "type Query {",
    ] {
        tmp.rejects("graphql", input);
    }
}

#[test]
fn generated_strings_are_quoted_and_depth_check_skips_comments_and_descriptions() {
    let tmp = Temp::new();
    let mut doc = document();
    let name = "x\"]() { throw Error('injetado') } //";
    doc["paths"]["/produtos"]["get"]["operationId"] = name.into();
    let code = tmp.sdk("openapi", &doc.to_string(), "quoted.ts", true);
    let expected = format!("[{}](args:", serde_json::to_string(name).unwrap());
    assert!(code.contains(&expected));
    let brackets = "[".repeat(128);
    let safe = format!("# {brackets}\n\"\"\"{brackets}\"\"\"\ntype Query {{ ok: Boolean! }}");
    tmp.sdk("graphql", &safe, "safe.ts", true);
    let nested = format!(
        "type Query {{ items: {brackets}String{} }}",
        "]".repeat(128)
    );
    assert!(
        tmp.sdk("graphql", &nested, "bad.ts", false)
            .contains("32 níveis")
    );
}
