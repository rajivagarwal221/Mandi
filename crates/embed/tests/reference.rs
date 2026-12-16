//! Our Rust model must give the same numbers as the original one in Python
//! (PyTorch), for English, Hindi script, a long text and one that is cut off.

use std::path::PathBuf;

use embed::{Embedder, SIZE};
use serde_json::Value;

fn model_dir() -> PathBuf {
    let dir = std::env::var("MODEL_DIR").expect("MODEL_DIR must be set (load .env)");
    // Tests run inside the crate's folder; the path is from the repo's root.
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(dir)
}

fn alike(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

#[test]
fn matches_the_original_and_knows_what_words_mean() {
    let e = Embedder::load(&model_dir()).unwrap();
    let cases: Value = serde_json::from_str(include_str!("reference.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let text = case["text"].as_str().unwrap();
        let got = e.embed(text).unwrap();
        assert_eq!(got.len(), SIZE);
        for (g, w) in got.iter().zip(case["first"].as_array().unwrap()) {
            let w = w.as_f64().unwrap() as f32;
            assert!((g - w).abs() < 1e-3, "{:.40}: {g} is not {w}", text);
        }
    }
    let v = |t| e.embed(t).unwrap();
    let gift = v("birthday gift");
    assert!(alike(&gift, &v("जन्मदिन का तोहफ़ा")) > 0.8);
    assert!(alike(&gift, &v("washing powder")) < 0.4);
    assert_eq!(v("").len(), SIZE);
}
