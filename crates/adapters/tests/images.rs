use adapters::images::{ImageStore, sniff};
use bytes::Bytes;
use uuid::Uuid;

fn env(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| panic!("{k} must be set (load .env)"))
}

fn store() -> ImageStore {
    ImageStore::new(
        &env("S3_ENDPOINT"),
        &env("S3_REGION"),
        &env("S3_BUCKET"),
        &env("S3_ACCESS_KEY_ID"),
        &env("S3_SECRET_ACCESS_KEY"),
        Some(&format!("test/{}", Uuid::now_v7().simple())),
    )
    .unwrap()
}

const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];

#[tokio::test]
async fn put_get_delete_roundtrip() {
    let store = store();
    let key = "products/p1/a.png";
    store.put(key, Bytes::from_static(PNG)).await.unwrap();
    let (bytes, mime) = store.get(key).await.unwrap().unwrap();
    assert_eq!(&bytes[..], PNG);
    assert_eq!(mime, "image/png");
    store.delete(key).await.unwrap();
    assert!(store.get(key).await.unwrap().is_none());
    assert!(
        store
            .get("products/p1/missing.png")
            .await
            .unwrap()
            .is_none()
    );
}

#[test]
fn sniff_detects_formats_and_rejects_pdf() {
    assert_eq!(sniff(PNG), Some(("png", "image/png")));
    assert_eq!(
        sniff(&[0xFF, 0xD8, 0xFF, 0xE0, 0]),
        Some(("jpg", "image/jpeg"))
    );
    assert_eq!(
        sniff(b"RIFF\x10\0\0\0WEBPVP8 "),
        Some(("webp", "image/webp"))
    );
    assert_eq!(sniff(b"%PDF-1.7\n"), None);
    assert_eq!(sniff(b""), None);
}
