//! CLIP (ViT-B/32) embeddings: pictures and phrases in one 512-number
//! space, so "rainy neon street" lands near pictures of one. The two
//! halves load separately: searches only need the text side (~250 MB),
//! the backfill job only the image side.

use anyhow::{Result, anyhow};
use candle::{DType, Device, Module, Tensor};
use candle_nn::{Linear, VarBuilder};
use candle_transformers::models::clip::{ClipConfig, text_model::ClipTextTransformer, vision_model::ClipVisionTransformer};
use std::path::Path;
use tokenizers::Tokenizer;

/// Embedding length (ViT-B/32 projection).
pub const DIM: usize = 512;
/// Name stored next to each embedding (a model change re-embeds everything).
pub const MODEL: &str = "clip-vit-b32";

const MEAN: [f32; 3] = [0.481_454_66, 0.457_827_5, 0.408_210_73];
const STD: [f32; 3] = [0.268_629_54, 0.261_302_58, 0.275_777_11];

fn weights(dir: &Path, device: &Device) -> Result<VarBuilder<'static>> {
    Ok(unsafe { VarBuilder::from_mmaped_safetensors(&[dir.join("model.safetensors")], DType::F32, device)? })
}

/// The text half: phrase -> unit vector.
pub struct ClipText {
    model: ClipTextTransformer,
    proj: Linear,
    tokenizer: Tokenizer,
    max_len: usize,
    pad: u32,
    device: Device,
}

impl ClipText {
    pub fn load(dir: &Path) -> Result<Self> {
        let device = Device::Cpu;
        let c = ClipConfig::vit_base_patch32();
        let vb = weights(dir, &device)?;
        let model = ClipTextTransformer::new(vb.pp("text_model"), &c.text_config)?;
        let proj = candle_nn::linear_no_bias(c.text_config.embed_dim, c.text_config.projection_dim, vb.pp("text_projection"))?;
        let tokenizer = Tokenizer::from_file(dir.join("tokenizer.json")).map_err(|e| anyhow!("clip tokenizer: {e}"))?;
        let pad = tokenizer.token_to_id("<|endoftext|>").ok_or_else(|| anyhow!("clip tokenizer has no <|endoftext|>"))?;
        Ok(Self { model, proj, tokenizer, max_len: c.text_config.max_position_embeddings, pad, device })
    }

    pub fn embed(&self, text: &str) -> Result<Vec<f32>> {
        let mut ids = self.tokenizer.encode(text, true).map_err(|e| anyhow!("clip tokenize: {e}"))?.get_ids().to_vec();
        if ids.len() > self.max_len {
            // Keep the end-of-text token last: the model reads its position.
            ids.truncate(self.max_len - 1);
            ids.push(self.pad);
        }
        ids.resize(self.max_len, self.pad);
        let input = Tensor::new(ids.as_slice(), &self.device)?.unsqueeze(0)?;
        let v = self.proj.forward(&self.model.forward(&input)?)?.squeeze(0)?.to_vec1::<f32>()?;
        let mut v = v;
        crate::normalize(&mut v);
        Ok(v)
    }
}

/// The image half: pictures -> unit vectors.
pub struct ClipVision {
    model: ClipVisionTransformer,
    proj: Linear,
    size: usize,
    device: Device,
}

impl ClipVision {
    pub fn load(dir: &Path) -> Result<Self> {
        let device = Device::Cpu;
        let c = ClipConfig::vit_base_patch32();
        let vb = weights(dir, &device)?;
        let model = ClipVisionTransformer::new(vb.pp("vision_model"), &c.vision_config)?;
        let proj = candle_nn::linear_no_bias(c.vision_config.embed_dim, c.vision_config.projection_dim, vb.pp("visual_projection"))?;
        Ok(Self { model, proj, size: c.vision_config.image_size, device })
    }

    /// CLIP's preprocessing: shortest side to 224 (bicubic), centre crop,
    /// RGB scaled to 0..1 then normalised by the training mean / std, CHW.
    fn pixels(&self, img: &image::DynamicImage) -> Vec<f32> {
        let s = self.size as u32;
        let (w, h) = (img.width().max(1), img.height().max(1));
        let scale = s as f32 / w.min(h) as f32;
        let (nw, nh) = (((w as f32 * scale).round() as u32).max(s), ((h as f32 * scale).round() as u32).max(s));
        let resized = img.resize_exact(nw, nh, image::imageops::FilterType::CatmullRom).to_rgb8();
        let (x0, y0) = ((nw - s) / 2, (nh - s) / 2);
        let mut out = vec![0f32; 3 * (s * s) as usize];
        let plane = (s * s) as usize;
        for y in 0..s {
            for x in 0..s {
                let p = resized.get_pixel(x0 + x, y0 + y);
                let i = (y * s + x) as usize;
                for c in 0..3 {
                    out[c * plane + i] = (p[c] as f32 / 255.0 - MEAN[c]) / STD[c];
                }
            }
        }
        out
    }

    /// One unit vector per image, in order.
    pub fn embed(&self, images: &[image::DynamicImage]) -> Result<Vec<Vec<f32>>> {
        if images.is_empty() {
            return Ok(Vec::new());
        }
        let s = self.size;
        let mut data = Vec::with_capacity(images.len() * 3 * s * s);
        for img in images {
            data.extend(self.pixels(img));
        }
        let input = Tensor::from_vec(data, (images.len(), 3, s, s), &self.device)?;
        let out = self.proj.forward(&self.model.forward(&input)?)?;
        let mut rows = out.to_vec2::<f32>()?;
        rows.iter_mut().for_each(|r| crate::normalize(r));
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn preprocessing_constants() {
        // Mid-grey maps close to 0 after normalisation.
        let v = (0.5 - super::MEAN[0]) / super::STD[0];
        assert!(v.abs() < 0.1);
    }
}
