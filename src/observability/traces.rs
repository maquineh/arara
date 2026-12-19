use std::{collections::HashMap, thread, time::Duration};

use axum::http::{HeaderMap, StatusCode};
use opentelemetry::{
    Context, KeyValue,
    propagation::TextMapPropagator,
    trace::{SpanKind, Status, TraceContextExt, Tracer, TracerProvider},
};
use opentelemetry_otlp::{SpanExporter, WithExportConfig, WithHttpConfig};
use opentelemetry_sdk::{
    Resource,
    propagation::TraceContextPropagator,
    trace::{SdkTracer, SdkTracerProvider},
};
use url::{Host, Url};

use super::Error;

pub(super) struct Traces {
    provider: SdkTracerProvider,
    tracer: SdkTracer,
}

fn endpoint(value: &str) -> Result<Url, Error> {
    let url = Url::parse(value).map_err(|_| Error::Endpoint)?;
    let local = match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain(host)) => host == "localhost",
        None => false,
    };
    if !(url.scheme() == "https" || (local && url.scheme() == "http"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::Endpoint);
    }
    Ok(url)
}

impl Traces {
    pub(super) fn new(service: &str, target: &str) -> Result<Self, Error> {
        let target = endpoint(target)?;
        // O processador do SDK exporta em uma thread própria. O cliente síncrono
        // também precisa ser criado fora do runtime do Tokio.
        let client = thread::Builder::new()
            .spawn(|| {
                reqwest::blocking::Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(Duration::from_secs(3))
                    .build()
            })
            .map_err(|_| Error::Exporter)?
            .join()
            .map_err(|_| Error::Exporter)?
            .map_err(|_| Error::Exporter)?;
        let exporter = SpanExporter::builder()
            .with_http()
            .with_http_client(client)
            .with_endpoint(target.to_string())
            .build()
            .map_err(|_| Error::Exporter)?;
        let resource = Resource::builder_empty()
            .with_service_name(service.to_owned())
            .build();
        let provider = SdkTracerProvider::builder()
            .with_resource(resource)
            .with_batch_exporter(exporter)
            .build();
        let tracer = provider.tracer("arara.http");
        Ok(Self { provider, tracer })
    }

    pub(super) fn start(&self, headers: &HeaderMap, method: &str, route: &str) -> Context {
        // Restrinja a propagação a traceparent. Nunca transporte baggage ou dados de fornecedor.
        let mut carrier = HashMap::new();
        let mut parents = headers.get_all("traceparent").iter();
        if let Some(value) = parents.next().and_then(|v| v.to_str().ok())
            && parents.next().is_none()
            && value.len() <= 256
        {
            carrier.insert("traceparent".to_owned(), value.to_owned());
        }
        let parent = TraceContextPropagator::new().extract_with_context(&Context::new(), &carrier);
        let span = self
            .tracer
            .span_builder(format!("{method} {route}"))
            .with_kind(SpanKind::Server)
            .with_attributes([
                KeyValue::new("http.request.method", method.to_owned()),
                KeyValue::new("http.route", route.to_owned()),
            ])
            .start_with_context(&self.tracer, &parent);
        parent.with_span(span)
    }

    pub(super) fn finish(cx: &Context, status: StatusCode) {
        let span = cx.span();
        span.set_attribute(KeyValue::new(
            "http.response.status_code",
            i64::from(status.as_u16()),
        ));
        if status.is_server_error() {
            span.set_status(Status::error("HTTP 5xx"));
        }
        span.end();
    }

    pub(super) async fn shutdown(&self) -> Result<(), Error> {
        let provider = self.provider.clone();
        let task = tokio::task::spawn_blocking(move || {
            provider.shutdown_with_timeout(Duration::from_secs(4))
        });
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .map_err(|_| Error::Shutdown)?
            .map_err(|_| Error::Shutdown)?
            .map_err(|_| Error::Shutdown)
    }
}

/// Propaga o span ativo para uma nova chamada HTTP feita dentro do handler.
pub fn inject_context(headers: &mut HeaderMap) {
    let mut carrier = HashMap::new();
    TraceContextPropagator::new().inject(&mut carrier);
    if let Some(value) = carrier.get("traceparent").and_then(|v| v.parse().ok()) {
        headers.insert("traceparent", value);
    }
}
