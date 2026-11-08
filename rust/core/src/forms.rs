//! The upload form's rules for the apps: the same code the server checks
//! uploads with and the website runs as WebAssembly (crate
//! `nyxframe-forms`).

use nyxframe_forms as forms;
use std::sync::Mutex;

/// A clean title prefill from a file name.
#[uniffi::export]
pub fn form_title_from_filename(name: String) -> String {
    forms::title_from_filename(&name)
}

/// Text with one space between words (what the server stores).
#[uniffi::export]
pub fn form_clean_text(text: String) -> String {
    forms::clean_text(&text)
}

/// Whether two category or subcategory names are the same name.
#[uniffi::export]
pub fn form_same_name(a: String, b: String) -> bool {
    forms::same_name(&a, &b)
}

/// The first problem with a post's placement (categories: main first, then
/// the extra ones), or nil when it's fine.
#[uniffi::export]
pub fn form_placement_error(categories: Vec<String>, subcategories: Vec<String>) -> Option<String> {
    forms::placement_error(&categories, &subcategories)
}

/// The most categories one post can be listed in.
#[uniffi::export]
pub fn form_max_categories() -> u32 {
    forms::MAX_CATEGORIES as u32
}

/// Suggestions: indices of `options` matching `query`, best first.
#[uniffi::export]
pub fn form_rank(query: String, options: Vec<String>, limit: u32) -> Vec<u32> {
    forms::rank(&query, &options, limit as usize)
}

/// The bulk-upload queue: every picked file gets its own details (the
/// app's form as JSON), filled in one after another; uploading starts once
/// all are filled, in the order they were picked.
#[derive(uniffi::Object)]
pub struct UploadBatch {
    inner: Mutex<forms::Batch>,
}

#[uniffi::export]
impl UploadBatch {
    #[uniffi::constructor]
    pub fn new(count: u32) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self { inner: Mutex::new(forms::Batch::new(count as usize)) })
    }

    pub fn len(&self) -> u32 {
        self.inner.lock().unwrap().len() as u32
    }

    /// The file whose details are on screen.
    pub fn current(&self) -> u32 {
        self.inner.lock().unwrap().current() as u32
    }

    pub fn select(&self, index: u32) -> bool {
        self.inner.lock().unwrap().select(index as usize)
    }

    pub fn save(&self, index: u32, details: String) {
        self.inner.lock().unwrap().save(index as usize, details)
    }

    pub fn clear(&self, index: u32) {
        self.inner.lock().unwrap().clear(index as usize)
    }

    pub fn details(&self, index: u32) -> Option<String> {
        self.inner.lock().unwrap().details(index as usize).map(str::to_string)
    }

    pub fn is_filled(&self, index: u32) -> bool {
        self.inner.lock().unwrap().is_filled(index as usize)
    }

    pub fn filled_count(&self) -> u32 {
        self.inner.lock().unwrap().filled_count() as u32
    }

    pub fn all_filled(&self) -> bool {
        self.inner.lock().unwrap().all_filled()
    }

    /// Save the current file and move to the next one still to fill in;
    /// nil when every file is filled in.
    pub fn advance(&self, details: String) -> Option<u32> {
        self.inner.lock().unwrap().advance(details).map(|i| i as u32)
    }

    pub fn remove(&self, index: u32) {
        self.inner.lock().unwrap().remove(index as usize)
    }

    /// The upload order (the order the files were picked in).
    pub fn order(&self) -> Vec<u32> {
        self.inner.lock().unwrap().order().into_iter().map(|i| i as u32).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_and_batch() {
        assert_eq!(form_title_from_filename("my-cool-clip.mp4".into()), "my cool clip");
        assert!(form_placement_error(vec!["Art".into(), "art".into()], vec![]).is_some());
        assert!(form_placement_error(vec!["Art".into(), "Games".into()], vec![]).is_none());
        let b = UploadBatch::new(2);
        assert_eq!(b.advance("{}".into()), Some(1));
        assert_eq!(b.advance("{}".into()), None);
        assert!(b.all_filled());
    }
}
