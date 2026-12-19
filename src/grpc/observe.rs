//! gRPC retorna falhas no cabeçalho inicial ou no trailer do último frame.
//! Observamos os frames sem alterar a ordem nem acumular o stream.
use super::{Body, GrpcMonitor, Relaxed, Response};
use axum::{body::Bytes, http::HeaderMap};
use http_body::{Body as HttpBody, Frame, SizeHint};
use std::{
    pin::Pin,
    task::{Context, Poll},
};

fn failed(headers: &HeaderMap) -> bool {
    headers.get("grpc-status").is_some_and(|code| code != "0")
}

pub(super) fn track(response: Response, metrics: GrpcMonitor) -> Response {
    if !response.status().is_success() || failed(response.headers()) {
        metrics.0.errors.fetch_add(1, Relaxed);
        return response;
    }
    response.map(|body| {
        Body::new(Observed {
            body,
            metrics: Some(metrics),
        })
    })
}

struct Observed {
    body: Body,
    metrics: Option<GrpcMonitor>,
}

impl HttpBody for Observed {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let frame = Pin::new(&mut self.body).poll_frame(cx);
        let error = match &frame {
            Poll::Ready(Some(Err(_))) => true,
            Poll::Ready(Some(Ok(frame))) => frame.trailers_ref().is_some_and(failed),
            _ => false,
        };
        if error && let Some(metrics) = self.metrics.take() {
            metrics.0.errors.fetch_add(1, Relaxed);
        }
        frame
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}
