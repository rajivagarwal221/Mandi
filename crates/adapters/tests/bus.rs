use adapters::bus::EventBus;
use domain::{Event, PRODUCT_DELETED, ProductDeleted, ProductId, ShopId};
use uuid::Uuid;

#[tokio::test]
async fn publish_lands_in_stream() {
    let url = std::env::var("NATS_URL").expect("NATS_URL must be set (load .env)");
    let client = async_nats::connect(url).await.unwrap();
    let prefix = format!("t{}", Uuid::now_v7().simple());
    let bus = EventBus::connect(client, &prefix).await.unwrap();
    assert_eq!(bus.stream_name(), prefix.to_uppercase());

    let id = ProductId::new();
    let event = Event::new(
        PRODUCT_DELETED,
        id.0,
        ProductDeleted {
            id,
            shop_id: ShopId::new(),
        },
    );
    bus.publish(&event).await.unwrap();

    let mut stream = bus.jetstream().get_stream(bus.stream_name()).await.unwrap();
    let msg = stream
        .get_last_raw_message_by_subject(&format!("{prefix}.product.deleted"))
        .await
        .unwrap();
    let back: Event<ProductDeleted> = serde_json::from_slice(&msg.payload).unwrap();
    assert_eq!(back, event);
    assert_eq!(stream.info().await.unwrap().state.messages, 1);
    bus.jetstream()
        .delete_stream(bus.stream_name())
        .await
        .unwrap();
}

#[tokio::test]
async fn publish_raw_dedupes_on_message_id() {
    let prefix = format!("t{}", Uuid::now_v7().simple());
    let bus = EventBus::connect(
        async_nats::connect(std::env::var("NATS_URL").unwrap())
            .await
            .unwrap(),
        &prefix,
    )
    .await
    .unwrap();
    let id = Uuid::now_v7();
    assert!(
        !bus.publish_raw("order.placed", id, b"{}".to_vec())
            .await
            .unwrap()
    );
    // Same id again (a relay retry after a crash): JetStream drops it.
    assert!(
        bus.publish_raw("order.placed", id, b"{}".to_vec())
            .await
            .unwrap()
    );
    let info = bus
        .jetstream()
        .get_stream(bus.stream_name())
        .await
        .unwrap()
        .cached_info()
        .clone();
    assert_eq!(info.state.messages, 1);
    bus.jetstream()
        .delete_stream(bus.stream_name())
        .await
        .unwrap();
}
