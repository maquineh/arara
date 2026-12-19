//! Execute `cargo run --no-default-features --features grpc --example grpc`.
//! Acrescente `-- serve` para aceitar chamadas até Ctrl+C com a configuração do ambiente.
use arara::grpc::{
    Grpc, authorized,
    tonic::transport::Channel,
    tonic_health::pb::{HealthCheckRequest, health_client::HealthClient},
    v1::{GetInfoRequest, runtime_client::RuntimeClient},
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().nth(1).as_deref() == Some("serve") {
        let server = Grpc::from_env("loja")?
            .ok_or("defina ARARA_GRPC_BIND e ARARA_GRPC_TOKEN")?
            .start()
            .await?;
        println!("gRPC em {}", server.local_addr());
        tokio::signal::ctrl_c().await?;
        server.shutdown().await?;
        return Ok(());
    }

    let (builder, token) = Grpc::loopback("loja")?;
    let server = builder.start().await?;
    let address = format!("http://{}", server.local_addr());
    let channel = Channel::from_shared(address)?.connect().await?;
    let mut health = HealthClient::new(channel.clone());
    let check = health
        .check(HealthCheckRequest {
            service: "arara.v1.Runtime".into(),
        })
        .await?
        .into_inner();
    println!("Saúde do serviço {:?}", check.status());

    let mut client = RuntimeClient::new(channel);
    let info = client
        .get_info(authorized(GetInfoRequest {}, &token)?)
        .await?
        .into_inner();
    println!(
        "{} usa Arara {} com {}",
        info.name,
        info.version,
        info.services.join(", ")
    );
    server.shutdown().await?;
    Ok(())
}
