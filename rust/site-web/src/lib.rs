//! The website's form helpers as WebAssembly. JavaScript only moves values
//! between the page and these calls; the rules live in `nyxframe-forms`
//! (the same code the server checks uploads with).

use nyxframe_forms as forms;
use wasm_bindgen::prelude::*;

/// A clean title prefill from a file name.
#[wasm_bindgen]
pub fn title_from_filename(name: &str) -> String {
    forms::title_from_filename(name)
}

/// Text with one space between words (what the server stores).
#[wasm_bindgen]
pub fn clean_text(text: &str) -> String {
    forms::clean_text(text)
}

/// Whether two category or subcategory names are the same name.
#[wasm_bindgen]
pub fn same_name(a: &str, b: &str) -> bool {
    forms::same_name(a, b)
}

/// The first problem with a post's placement (categories: main first,
/// then the extra ones), or an empty string when it's fine.
#[wasm_bindgen]
pub fn placement_error(categories: Vec<String>, subcategories: Vec<String>) -> String {
    forms::placement_error(&categories, &subcategories).unwrap_or_default()
}

/// Positions that repeat an earlier name in the same list: categories
/// first, then subcategories offset by the number of categories.
#[wasm_bindgen]
pub fn repeated(categories: Vec<String>, subcategories: Vec<String>) -> Vec<u32> {
    let n = categories.len() as u32;
    forms::clashes(&categories, &subcategories)
        .into_iter()
        .map(|c| match c.kind {
            forms::Kind::Category => c.second as u32,
            forms::Kind::Subcategory => n + c.second as u32,
        })
        .collect()
}

/// The most categories one post can be listed in.
#[wasm_bindgen]
pub fn max_categories() -> u32 {
    forms::MAX_CATEGORIES as u32
}

/// The most subcategories one post can have.
#[wasm_bindgen]
pub fn max_subcategories() -> u32 {
    forms::MAX_SUBCATEGORIES as u32
}

/// Dropdown search: indices of `options` matching `query`, best first.
#[wasm_bindgen]
pub fn rank(query: &str, options: Vec<String>, limit: u32) -> Vec<u32> {
    forms::rank(query, &options, limit as usize)
}

/// The bulk-upload queue (see `nyxframe_forms::Batch`). `details` are
/// whatever the page saves for a file (its form as JSON).
#[wasm_bindgen]
pub struct Batch(forms::Batch);

#[wasm_bindgen]
impl Batch {
    #[wasm_bindgen(constructor)]
    pub fn new(count: u32) -> Batch {
        Batch(forms::Batch::new(count as usize))
    }
    pub fn len(&self) -> u32 {
        self.0.len() as u32
    }
    pub fn current(&self) -> u32 {
        self.0.current() as u32
    }
    pub fn select(&mut self, index: u32) -> bool {
        self.0.select(index as usize)
    }
    pub fn save(&mut self, index: u32, details: String) {
        self.0.save(index as usize, details)
    }
    pub fn clear(&mut self, index: u32) {
        self.0.clear(index as usize)
    }
    /// A file's saved details, or undefined.
    pub fn details(&self, index: u32) -> Option<String> {
        self.0.details(index as usize).map(str::to_string)
    }
    pub fn is_filled(&self, index: u32) -> bool {
        self.0.is_filled(index as usize)
    }
    pub fn filled_count(&self) -> u32 {
        self.0.filled_count() as u32
    }
    pub fn all_filled(&self) -> bool {
        self.0.all_filled()
    }
    /// Next file to fill in after `after`, or -1.
    pub fn next_unfilled(&self, after: u32) -> i32 {
        self.0.next_unfilled(after as usize).map_or(-1, |i| i as i32)
    }
    /// Save the current file and move on; -1 when all are filled in.
    pub fn advance(&mut self, details: String) -> i32 {
        self.0.advance(details).map_or(-1, |i| i as i32)
    }
    pub fn remove(&mut self, index: u32) {
        self.0.remove(index as usize)
    }
    /// Upload order (the order the files were picked in).
    pub fn order(&self) -> Vec<u32> {
        self.0.order().into_iter().map(|i| i as u32).collect()
    }
}

fn settings_lookup(settings: &str) -> impl Fn(&str) -> Option<String> + '_ {
    move |key| settings.lines().filter_map(|l| l.split_once('=')).find(|(k, _)| *k == key).map(|(_, v)| v.to_string())
}

/// The site look for the Appearance editor's live preview. `settings` is
/// one `key=value` per line (the form's fields); the answer is one
/// `data-x=value` / `--x=value` per line, exactly what the server renders.
#[wasm_bindgen]
pub fn site_look(settings: &str) -> String {
    forms::look::site(&settings_lookup(settings)).encode()
}

/// The channel look (same format) for the channel preview.
#[wasm_bindgen]
pub fn channel_look(settings: &str) -> String {
    forms::look::channel(&settings_lookup(settings)).encode()
}
