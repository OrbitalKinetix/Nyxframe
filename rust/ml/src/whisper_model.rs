//! Whisper's network (encoder + decoder) with incremental decoding.
//!
//! Same weights and math as `candle_transformers::models::whisper::model`
//! (OpenAI's model.py), with one change that matters on a CPU: the decoder
//! keeps a self-attention key/value cache. candle's version only caches the
//! cross-attention (audio) keys and re-runs every earlier token through all
//! decoder layers at each step, so a window of n tokens cost ~n²/2 token
//! passes; here each step runs only the new token (n passes). Output tokens
//! are the same (greedy decoding over identical logits up to float rounding).

use candle::{Device, IndexOp, Result, Tensor};
use candle_nn::{Conv1d, Conv1dConfig, Embedding, LayerNorm, Linear, Module, VarBuilder};
use candle_transformers::models::whisper::Config;

fn conv1d(cin: usize, cout: usize, k: usize, cfg: Conv1dConfig, vb: VarBuilder) -> Result<Conv1d> {
    Ok(Conv1d::new(vb.get((cout, cin, k), "weight")?, Some(vb.get(cout, "bias")?), cfg))
}

fn layer_norm(size: usize, vb: VarBuilder) -> Result<LayerNorm> {
    Ok(LayerNorm::new(vb.get(size, "weight")?, vb.get(size, "bias")?, 1e-5))
}

struct Attention {
    query: Linear,
    key: Linear,
    value: Linear,
    out: Linear,
    n_head: usize,
}

impl Attention {
    fn load(n: usize, n_head: usize, vb: VarBuilder) -> Result<Self> {
        Ok(Self {
            query: candle_nn::linear(n, n, vb.pp("q_proj"))?,
            key: candle_nn::linear_no_bias(n, n, vb.pp("k_proj"))?,
            value: candle_nn::linear(n, n, vb.pp("v_proj"))?,
            out: candle_nn::linear(n, n, vb.pp("out_proj"))?,
            n_head,
        })
    }

    /// (batch, ctx, state) -> (batch, head, ctx, state/head)
    fn heads(&self, x: &Tensor) -> Result<Tensor> {
        let (b, c, s) = x.dims3()?;
        x.reshape((b, c, self.n_head, s / self.n_head))?.transpose(1, 2)
    }

    /// Keys and values of `x`, split into heads (cached by the caller).
    fn kv(&self, x: &Tensor) -> Result<(Tensor, Tensor)> {
        Ok((self.heads(&self.key.forward(x)?)?.contiguous()?, self.heads(&self.value.forward(x)?)?.contiguous()?))
    }

    /// Attention of `x`'s queries over head-split `k`/`v`, with an optional
    /// additive mask (q_len, k_len).
    fn attend(&self, x: &Tensor, k: &Tensor, v: &Tensor, mask: Option<&Tensor>) -> Result<Tensor> {
        let (_, _, n_state) = x.dims3()?;
        // OpenAI scales q and k by d^-0.25 each.
        let scale = ((n_state / self.n_head) as f64).powf(-0.25);
        let q = (self.heads(&self.query.forward(x)?)? * scale)?;
        let kt = (k.transpose(2, 3)? * scale)?;
        let mut qk = q.contiguous()?.matmul(&kt.contiguous()?)?;
        if let Some(m) = mask {
            qk = qk.broadcast_add(m)?;
        }
        let w = candle_nn::ops::softmax_last_dim(&qk)?;
        let wv = w.matmul(v)?.transpose(1, 2)?.flatten_from(2)?;
        self.out.forward(&wv)
    }
}

struct Block {
    attn: Attention,
    attn_ln: LayerNorm,
    cross: Option<(Attention, LayerNorm)>,
    fc1: Linear,
    fc2: Linear,
    mlp_ln: LayerNorm,
}

impl Block {
    fn load(n: usize, n_head: usize, cross: bool, vb: VarBuilder) -> Result<Self> {
        let cross = if cross { Some((Attention::load(n, n_head, vb.pp("encoder_attn"))?, layer_norm(n, vb.pp("encoder_attn_layer_norm"))?)) } else { None };
        Ok(Self {
            attn: Attention::load(n, n_head, vb.pp("self_attn"))?,
            attn_ln: layer_norm(n, vb.pp("self_attn_layer_norm"))?,
            cross,
            fc1: candle_nn::linear(n, n * 4, vb.pp("fc1"))?,
            fc2: candle_nn::linear(n * 4, n, vb.pp("fc2"))?,
            mlp_ln: layer_norm(n, vb.pp("final_layer_norm"))?,
        })
    }

    fn mlp(&self, x: &Tensor) -> Result<Tensor> {
        x + self.fc2.forward(&self.fc1.forward(&self.mlp_ln.forward(x)?)?.gelu()?)?
    }
}

pub struct Encoder {
    conv1: Conv1d,
    conv2: Conv1d,
    pos: Tensor,
    blocks: Vec<Block>,
    ln_post: LayerNorm,
}

fn sinusoids(length: usize, channels: usize, device: &Device) -> Result<Tensor> {
    let inc = 10000f32.ln() / (channels / 2 - 1) as f32;
    let inv: Vec<f32> = (0..channels / 2).map(|i| (i as f32 * -inc).exp()).collect();
    let inv = Tensor::new(inv.as_slice(), device)?.unsqueeze(0)?;
    let t = Tensor::arange(0, length as u32, device)?.to_dtype(candle::DType::F32)?.unsqueeze(1)?;
    let sh = (length, channels / 2);
    let st = (t.broadcast_as(sh)? * inv.broadcast_as(sh)?)?;
    Tensor::cat(&[st.sin()?, st.cos()?], 1)
}

impl Encoder {
    fn load(vb: VarBuilder, cfg: &Config) -> Result<Self> {
        let n = cfg.d_model;
        let c1 = Conv1dConfig { padding: 1, stride: 1, groups: 1, dilation: 1, cudnn_fwd_algo: None };
        let c2 = Conv1dConfig { padding: 1, stride: 2, groups: 1, dilation: 1, cudnn_fwd_algo: None };
        Ok(Self {
            conv1: conv1d(cfg.num_mel_bins, n, 3, c1, vb.pp("conv1"))?,
            conv2: conv1d(n, n, 3, c2, vb.pp("conv2"))?,
            pos: sinusoids(cfg.max_source_positions, n, vb.device())?,
            blocks: (0..cfg.encoder_layers).map(|i| Block::load(n, cfg.encoder_attention_heads, false, vb.pp(format!("layers.{i}")))).collect::<Result<_>>()?,
            ln_post: layer_norm(n, vb.pp("layer_norm"))?,
        })
    }

    /// Mel (1, mels, 3000) -> audio features (1, 1500, state).
    pub fn forward(&self, mel: &Tensor) -> Result<Tensor> {
        let x = self.conv1.forward(mel)?.gelu()?;
        let x = self.conv2.forward(&x)?.gelu()?.transpose(1, 2)?;
        let (_, len, _) = x.dims3()?;
        let mut x = x.broadcast_add(&self.pos.narrow(0, 0, len)?)?;
        for b in &self.blocks {
            let h = b.attn_ln.forward(&x)?;
            let (k, v) = b.attn.kv(&h)?;
            x = (&x + b.attn.attend(&h, &k, &v, None)?)?;
            x = b.mlp(&x)?;
        }
        self.ln_post.forward(&x)
    }
}

pub struct Decoder {
    embed: Embedding,
    pos: Tensor,
    blocks: Vec<Block>,
    ln: LayerNorm,
    device: Device,
}

/// Decoding state for one audio window: cross-attention K/V per layer
/// (computed once) and the growing self-attention K/V per layer.
pub struct DecodeState {
    cross: Vec<(Tensor, Tensor)>,
    selfkv: Vec<Option<(Tensor, Tensor)>>,
    /// Tokens already fed in (the position of the next one).
    len: usize,
}

impl Decoder {
    fn load(vb: VarBuilder, cfg: &Config) -> Result<Self> {
        let n = cfg.d_model;
        Ok(Self {
            embed: candle_nn::embedding(cfg.vocab_size, n, vb.pp("embed_tokens"))?,
            pos: vb.get((cfg.max_target_positions, n), "embed_positions.weight")?,
            blocks: (0..cfg.decoder_layers).map(|i| Block::load(n, cfg.decoder_attention_heads, true, vb.pp(format!("layers.{i}")))).collect::<Result<_>>()?,
            ln: layer_norm(n, vb.pp("layer_norm"))?,
            device: vb.device().clone(),
        })
    }

    /// Starts decoding against `audio` (1, 1500, state).
    pub fn start(&self, audio: &Tensor) -> Result<DecodeState> {
        let mut cross = Vec::with_capacity(self.blocks.len());
        for b in &self.blocks {
            let (a, _) = b.cross.as_ref().expect("decoder blocks have cross-attention");
            cross.push(a.kv(audio)?);
        }
        Ok(DecodeState { cross, selfkv: vec![None; self.blocks.len()], len: 0 })
    }

    /// Feeds `tokens` (the prompt first, then one token per step) and returns
    /// the hidden states for them, (1, tokens.len(), state).
    pub fn step(&self, st: &mut DecodeState, tokens: &[u32]) -> Result<Tensor> {
        let n = tokens.len();
        let t = Tensor::new(tokens, &self.device)?.unsqueeze(0)?;
        let mut x = self.embed.forward(&t)?.broadcast_add(&self.pos.narrow(0, st.len, n)?)?;
        // Causal mask inside this chunk only (cached positions are all visible).
        let mask = if n > 1 {
            let past = st.len;
            let m: Vec<f32> = (0..n).flat_map(|i| (0..past + n).map(move |j| if j > past + i { f32::NEG_INFINITY } else { 0.0 })).collect();
            Some(Tensor::from_vec(m, (n, past + n), &self.device)?)
        } else {
            None
        };
        for (i, b) in self.blocks.iter().enumerate() {
            let h = b.attn_ln.forward(&x)?;
            let (k_new, v_new) = b.attn.kv(&h)?;
            let (k, v) = match st.selfkv[i].take() {
                Some((k0, v0)) => (Tensor::cat(&[&k0, &k_new], 2)?, Tensor::cat(&[&v0, &v_new], 2)?),
                None => (k_new, v_new),
            };
            x = (&x + b.attn.attend(&h, &k, &v, mask.as_ref())?)?;
            st.selfkv[i] = Some((k, v));
            let (ca, cln) = b.cross.as_ref().expect("decoder blocks have cross-attention");
            let (ck, cv) = &st.cross[i];
            x = (&x + ca.attend(&cln.forward(&x)?, ck, cv, None)?)?;
            x = b.mlp(&x)?;
        }
        st.len += n;
        self.ln.forward(&x)
    }

    /// Hidden states (1, n, state) -> logits (1, n, vocab).
    pub fn logits(&self, x: &Tensor) -> Result<Tensor> {
        let w = self.embed.embeddings().broadcast_left(x.dim(0)?)?;
        x.matmul(&w.t()?)
    }

    /// Logits of position `i` of `x`, as a (vocab,) tensor.
    pub fn logits_at(&self, x: &Tensor, i: usize) -> Result<Tensor> {
        self.logits(&x.i((.., i..i + 1))?)?.i(0)?.i(0)
    }
}

pub struct Model {
    pub encoder: Encoder,
    pub decoder: Decoder,
}

impl Model {
    pub fn load(vb: &VarBuilder, cfg: &Config) -> Result<Self> {
        Ok(Self { encoder: Encoder::load(vb.pp("model.encoder"), cfg)?, decoder: Decoder::load(vb.pp("model.decoder"), cfg)? })
    }
}
