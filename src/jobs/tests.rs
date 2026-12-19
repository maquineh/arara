use super::*;

#[test]
fn config_and_names_do_not_accept_ambiguous_destinations() {
    for queue in ["", "amq.testing", "recibos.dead", "a/b", "a b", "jobs\n"] {
        assert!(!valid_config("amqp://localhost", queue));
    }
    assert!(!valid_config("http://localhost/", "jobs"));
    assert!(!valid_config("amqp://", "jobs"));
    assert!(valid_config(
        "amqps://mq.example.org/%2f",
        "loja.recibos-v1"
    ));
    assert!(!valid_name(&"a".repeat(129)));
}

#[test]
fn retries_keep_payload_tenant_and_id() {
    let first = Job {
        id: "j-1".into(),
        tenant: "loja_a".into(),
        attempt: 1,
        payload: u64::MAX,
    };
    let bytes = first.encode().unwrap();
    let (mut raw, n) = decode::<u64>(&bytes).unwrap();
    assert_eq!(n, u64::MAX);
    raw.attempt += 1;
    let bytes = raw.encode().unwrap();
    let (second, n) = decode::<u64>(&bytes).unwrap();
    assert_eq!(second.id, first.id);
    assert_eq!(second.tenant, first.tenant);
    assert_eq!(second.attempt, 2);
    assert_eq!(n, first.payload);
}

#[test]
fn invalid_envelopes_never_reach_the_handler() {
    let samples = [
        r#"{"id":"x","tenant":"","attempt":1,"payload":5}"#,
        r#"{"id":"x","tenant":"a","attempt":0,"payload":5}"#,
        r#"{"id":"x","tenant":"a","attempt":4,"payload":5}"#,
        r#"{"id":"x","tenant":"a","attempt":1,"payload":"x"}"#,
        r#"{"id":"x","tenant":"a","tenant":"b","attempt":1,"payload":5}"#,
        r#"["x","a",1,5]"#,
    ];
    for raw in samples {
        assert!(decode::<u64>(raw.as_bytes()).is_none());
    }
    let job = Job {
        id: "1".into(),
        tenant: "a".into(),
        payload: "a".repeat(MAX_BYTES),
        attempt: 1,
    };
    assert_eq!(job.encode(), Err(JobError::InvalidJob));
}

#[tokio::test]
#[ignore = "requer ARARA_RABBITMQ_TEST_URL em um vhost descartável"]
async fn rabbitmq_live_ack_retry_dead_letter_and_redelivery() {
    timeout(Duration::from_secs(30), live())
        .await
        .expect("limite do teste RabbitMQ");
}

async fn live() {
    let url = env::var("ARARA_RABBITMQ_TEST_URL").expect("configure ARARA_RABBITMQ_TEST_URL");
    let name = format!("arara.test.{:032x}", rand::random::<u128>());
    let queue = JobQueue::<u64>::connect(&url, &name).await.unwrap();
    let broker = &queue.broker;
    let channel = &broker.connection.create_channel().await.unwrap();
    channel.confirm_select(Default::default()).await.unwrap();
    send(channel, &name, b"invalido", None, "invalid")
        .await
        .unwrap();
    let id = queue.publish("loja_a", 40).await.unwrap();
    assert_eq!(id.len(), 32);
    for n in [41, 42, 43] {
        queue
            .publish_with_id(&format!("job-{n}"), "loja_b", n)
            .await
            .unwrap();
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut signal = Some(tx);
    let mut attempts = vec![];
    queue
        .work(
            |job| {
                let n = job.payload;
                if n == 40 {
                    assert_eq!(job.tenant, "loja_a");
                    assert_eq!(job.id, id);
                } else {
                    assert_eq!(job.tenant, "loja_b");
                    assert_eq!(job.id, format!("job-{n}"));
                }
                attempts.push((n, job.attempt));
                if attempts.len() == 7 {
                    signal.take().unwrap().send(()).unwrap();
                }
                async move {
                    match (n, job.attempt) {
                        (41, 1) | (43, _) => Err(HandlerError::Retry),
                        (42, _) => Err(HandlerError::Reject),
                        _ => Ok(()),
                    }
                }
            },
            async { rx.await.unwrap() },
        )
        .await
        .unwrap();
    attempts.sort_unstable();
    assert_eq!(
        attempts,
        [
            (40, 1),
            (41, 1),
            (41, 2),
            (42, 1),
            (43, 1),
            (43, 2),
            (43, 3)
        ]
    );
    assert!(
        channel
            .basic_get(&name, Default::default())
            .await
            .unwrap()
            .is_none()
    );
    let mut failures = vec![];
    while let Some(message) = channel
        .basic_get(&broker.dead, Default::default())
        .await
        .unwrap()
    {
        assert_eq!(*message.properties.delivery_mode(), Some(2));
        if message.data == b"invalido" {
            failures.push((0, 0));
        } else {
            let (job, n) = decode::<u64>(&message.data).unwrap();
            failures.push((n, job.attempt));
        }
        assert!(message.ack(Default::default()).await.unwrap());
    }
    failures.sort_unstable();
    assert_eq!(failures, [(0, 0), (42, 1), (43, 3)]);

    // Simula perda da rota da fila de falhas. A publicação obrigatória
    // devolvida não pode resultar em ACK da entrega original.
    channel
        .queue_delete(&broker.dead, Default::default())
        .await
        .unwrap();
    let last = queue.publish("loja_a", 99).await.unwrap();
    let result = queue
        .work(
            |_| async { Err(HandlerError::Reject) },
            std::future::pending(),
        )
        .await;
    assert_eq!(result, Err(JobError::Unconfirmed));
    let recovered = channel
        .basic_get(&name, Default::default())
        .await
        .unwrap()
        .unwrap();
    assert!(recovered.redelivered);
    let (original, n) = decode::<u64>(&recovered.data).unwrap();
    assert_eq!(original.id, last);
    assert_eq!(n, 99);
    assert!(recovered.ack(Default::default()).await.unwrap());
    channel
        .queue_delete(&name, Default::default())
        .await
        .unwrap();
    assert_eq!(queue.publish("loja_a", 1).await, Err(JobError::Unconfirmed));
    queue.close().await.unwrap();
}
