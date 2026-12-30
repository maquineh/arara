# Esteira de segurança Rust

[English](README.md)

A esteira roda em pull requests, em alterações na main, às segundas-feiras às 08h23 UTC e por disparo manual. A release do Arara exige a aprovação dos mesmos testes antes de simular, validar no Oracle ou publicar. O bloqueio de merge depende das regras da branch.

| Verificação | Como interpretar |
| --- | --- |
| Dependências | O cargo-audit compara as versões travadas com a base RustSec. Uma vulnerabilidade conhecida ou um erro de execução reprova a etapa. Avisos de manutenção aparecem separadamente. O framework e o operador têm resultados próprios. |
| Segredos | O Gitleaks procura credenciais no histórico e nos arquivos do checkout e oculta os valores nos logs. Se o achado for uma credencial real, revogue ou troque o segredo. |
| Clippy e unsafe | Erros de compilação, diagnósticos das categorias correctness e suspicious e uso de unsafe identificado nos alvos locais reprovam a etapa. Outros avisos do Clippy ficam visíveis. O escopo é o código compilado do projeto no Linux, com todas as features. |
| Testes | O Cargo executa a suíte do workspace e a do operador. Testes marcados como ignorados, inclusive os que exigem infraestrutura externa, aparecem com esse estado. |
| Login e permissões | Uma etapa independente usa provedores locais e chaves temporárias. Verifica login, expiração, rejeição de tokens inválidos e acesso à rota. Ausência de credencial deve retornar 401. Identidade válida sem a permissão deve retornar 403. |

## Reutilizar em outro projeto

Use o [exemplo de workflow](README.md#use-in-another-repository). Depois da publicação, substitua `APPROVED_COMMIT_SHA` pelo SHA completo da revisão aprovada e escolha a versão do Rust. Informe um manifesto por workspace com Cargo.lock próprio. A esteira pressupõe que as features possam ser compiladas juntas no Ubuntu x86-64. Também é possível copiar o YAML reutilizável para o projeto e chamá-lo pelo caminho relativo.

O workflow executa os testes do repositório que fez a chamada. Em um serviço com autenticação, cubra pelo menos acesso sem credencial, acesso com papel ou tenant incorreto e acesso com permissão válida. A etapa específica de identidade do Arara fica no workflow chamador.

Para repetir a verificação de identidade no Arara, execute `cargo +1.98.0 test --locked -p arara --features auth,keycloak --lib --test oidc`. Para rastrear uma dependência apontada, use `cargo tree --locked --workspace --all-features -i PACOTE`. Ao atualizar um scanner, confira a versão e o checksum fixados no workflow.
