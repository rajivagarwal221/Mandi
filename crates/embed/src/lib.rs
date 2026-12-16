//! Turns text into a vector that captures its meaning (design §7.4), with a
//! small multilingual model running on this machine's processor. Texts that
//! mean similar things, even in different languages, get similar vectors.

use std::path::Path;

use anyhow::{Context, anyhow};
use candle_core::{DType, Device, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::bert::{BertModel, Config};
use tokenizers::{Tokenizer, TruncationParams};

/// Numbers in one vector.
pub const SIZE: usize = 384;
/// Word pieces read from one text, as the model was trained.
const MAX_TOKENS: usize = 128;

pub struct Embedder {
    model: BertModel,
    tokenizer: Tokenizer,
}

impl Embedder {
    /// Loads `paraphrase-multilingual-MiniLM-L12-v2` from a folder filled by
    /// `deploy/models/get.sh`. Takes about a second and 500 MB of memory.
    pub fn load(dir: &Path) -> anyhow::Result<Embedder> {
        let missing = || format!("no model in {} (run deploy/models/get.sh)", dir.display());
        let config = std::fs::read(dir.join("config.json")).with_context(missing)?;
        let config: Config = serde_json::from_slice(&config)?;
        let weights = std::fs::read(dir.join("model.safetensors")).with_context(missing)?;
        let vars = VarBuilder::from_buffered_safetensors(weights, DType::F32, &Device::Cpu)?;
        let mut tokenizer =
            Tokenizer::from_file(dir.join("tokenizer.json")).map_err(|e| anyhow!("{e}"))?;
        tokenizer.with_padding(None);
        tokenizer
            .with_truncation(Some(TruncationParams {
                max_length: MAX_TOKENS,
                ..Default::default()
            }))
            .map_err(|e| anyhow!("{e}"))?;
        Ok(Embedder {
            model: BertModel::load(vars, &config)?,
            tokenizer,
        })
    }

    /// The text's vector, scaled to length 1. Uses the processor for some
    /// 25 ms, so call it off the async threads.
    pub fn embed(&self, text: &str) -> anyhow::Result<Vec<f32>> {
        let tokens = self
            .tokenizer
            .encode(text, true)
            .map_err(|e| anyhow!("{e}"))?;
        let ids = Tensor::new(tokens.get_ids(), &Device::Cpu)?.unsqueeze(0)?;
        let words = self.model.forward(&ids, &ids.zeros_like()?, None)?;
        // The sentence is the average of its word pieces.
        let sentence = words.mean(1)?.squeeze(0)?;
        let length = sentence.sqr()?.sum_all()?.sqrt()?;
        Ok(sentence.broadcast_div(&length)?.to_vec1()?)
    }
}
