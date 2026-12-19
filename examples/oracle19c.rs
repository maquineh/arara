//! Sonda executada pelo roteiro de homologação em schema exclusivo, vazio e descartável.
use arara::db::Oracle;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let db = Oracle::from_env().await?;
    let (version, schema, session_user, objects, network) = db
        .read(|c| {
            c.query_one::<(String, String, String, i64, String)>(
                "SELECT version_full, SYS_CONTEXT('USERENV','CURRENT_SCHEMA'),
             SYS_CONTEXT('USERENV','SESSION_USER'), (SELECT COUNT(*) FROM user_objects),
             SYS_CONTEXT('USERENV','NETWORK_PROTOCOL')
             FROM product_component_version WHERE product LIKE 'Oracle Database%'",
                &[],
            )
        })
        .await?;
    if version.split('.').next() != Some("19") || !network.eq_ignore_ascii_case("tcps") {
        return Err("é necessário Oracle Database 19c via TCPS".into());
    }
    let expected = std::env::var("ARARA_ORACLE_TEST_SCHEMA")?;
    if schema != expected
        || session_user != expected
        || !expected.starts_with("ARARA_TEST_")
        || objects != 0
    {
        return Err("exige schema vazio ARARA_TEST_* idêntico ao usuário da sessão".into());
    }
    println!("Oracle Database {version}, TCPS, schema descartável vazio confirmado");
    db.transaction(|c| {
        c.execute(
            include_str!("../sql/oracle.sql")
                .trim()
                .trim_end_matches(';'),
            &[],
        )
    })
    .await?;
    Ok(())
}
