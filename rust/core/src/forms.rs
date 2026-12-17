//! The upload form's rules for the apps: the same code the server checks
//! uploads with and the website runs as WebAssembly (crate
//! `nyxframe-forms`).

use nyxframe_forms as forms;
use std::collections::HashMap;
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

/// The most subcategories one post can have.
#[uniffi::export]
pub fn form_max_subcategories() -> u32 {
    forms::MAX_SUBCATEGORIES as u32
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
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).len() as u32
    }

    /// The file whose details are on screen.
    pub fn current(&self) -> u32 {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).current() as u32
    }

    pub fn select(&self, index: u32) -> bool {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).select(index as usize)
    }

    pub fn save(&self, index: u32, details: String) {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).save(index as usize, details)
    }

    pub fn clear(&self, index: u32) {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).clear(index as usize)
    }

    pub fn details(&self, index: u32) -> Option<String> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).details(index as usize).map(str::to_string)
    }

    pub fn is_filled(&self, index: u32) -> bool {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).is_filled(index as usize)
    }

    pub fn filled_count(&self) -> u32 {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).filled_count() as u32
    }

    pub fn all_filled(&self) -> bool {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).all_filled()
    }

    /// Save the current file and move to the next one still to fill in;
    /// nil when every file is filled in.
    pub fn advance(&self, details: String) -> Option<u32> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).advance(details).map(|i| i as u32)
    }

    pub fn remove(&self, index: u32) {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).remove(index as usize)
    }

    /// The upload order (the order the files were picked in).
    pub fn order(&self) -> Vec<u32> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).order().into_iter().map(|i| i as u32).collect()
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

/// What the app's upload screen collected. `upload_form_fields` turns it into
/// the form fields the server's upload endpoints take (direct upload and the
/// chunked upload's finish request use the same ones).
#[derive(uniffi::Record, Clone, Debug, Default)]
pub struct UploadFormValues {
    pub title: String,
    pub description: String,
    pub category_id: Option<i64>,
    pub category_name: String,
    pub tags: String,
    pub is_adult: bool,
    pub visibility: String,
    pub comments_enabled: bool,
    pub downloads_enabled: bool,
    pub auto_ai: bool,
    pub publish_at: Option<String>,
    pub check_site_duplicates: bool,
    /// From the staged-thumbnail call: a custom thumbnail for a video.
    pub thumbnail_token: Option<String>,
    /// Subcategories of the main category, by name (new ones are made).
    pub subcategory_names: Vec<String>,
    /// More categories the post is also listed in, by name.
    pub extra_category_names: Vec<String>,
    /// Where the media came from; a YouTube link also imports its comments,
    /// description and chapters.
    pub source_url: String,
    /// Videos: cut from / to (seconds; from `upload_edits`).
    #[uniffi(default = None)]
    pub trim_start: Option<f64>,
    #[uniffi(default = None)]
    pub trim_end: Option<f64>,
    /// Turn clockwise: 0, 90, 180 or 270 (videos and pictures).
    #[uniffi(default = 0)]
    pub rotate: i32,
    /// Keep a picture's camera info and location (removed by default).
    #[uniffi(default = false)]
    pub keep_metadata: bool,
}

/// The upload form fields for `values`.
#[uniffi::export]
pub fn upload_form_fields(values: UploadFormValues) -> HashMap<String, String> {
    let b = |v: bool| if v { "true" } else { "false" }.to_string();
    let mut form: HashMap<String, String> = [
        ("title", values.title),
        ("description", values.description),
        ("category_name", values.category_name),
        ("tags", values.tags),
        ("is_adult", b(values.is_adult)),
        ("visibility", values.visibility),
        ("comments_enabled", b(values.comments_enabled)),
        ("downloads_enabled", b(values.downloads_enabled)),
        ("auto_ai", b(values.auto_ai)),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    if let Some(id) = values.category_id {
        form.insert("category_id".into(), id.to_string());
    }
    if let Some(at) = values.publish_at.filter(|s| !s.is_empty()) {
        form.insert("publish_at".into(), at);
    }
    if values.check_site_duplicates {
        form.insert("check_site_duplicates".into(), "true".into());
    }
    if let Some(t) = values.thumbnail_token.filter(|s| !s.is_empty()) {
        form.insert("thumbnail_token".into(), t);
    }
    let list = |names: Vec<String>| -> Option<String> {
        let names: Vec<String> = names.iter().map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).collect();
        (!names.is_empty()).then(|| serde_json::to_string(&names).unwrap_or_default())
    };
    if let Some(j) = list(values.subcategory_names) {
        form.insert("subcategory_names_json".into(), j);
    }
    if let Some(j) = list(values.extra_category_names) {
        form.insert("extra_category_names_json".into(), j);
    }
    let edits = crate::uploads::upload_edits(values.trim_start.map(|s| s.to_string()).unwrap_or_default(), values.trim_end.map(|s| s.to_string()).unwrap_or_default(), values.rotate);
    if edits.error.is_none() {
        if let Some(s) = edits.trim_start {
            form.insert("trim_start".into(), format!("{s:.3}"));
        }
        if let Some(e) = edits.trim_end {
            form.insert("trim_end".into(), format!("{e:.3}"));
        }
    }
    if edits.rotate != 0 {
        form.insert("rotate".into(), edits.rotate.to_string());
    }
    if values.keep_metadata {
        form.insert("keep_metadata".into(), "true".into());
    }
    let source = values.source_url.trim();
    if !source.is_empty() {
        form.insert("source_url".into(), source.to_string());
    }
    form
}

#[cfg(test)]
mod upload_form_tests {
    use super::*;

    #[test]
    fn upload_form_carries_edits() {
        let f = upload_form_fields(UploadFormValues { trim_start: Some(75.0), trim_end: Some(120.5), rotate: -90, keep_metadata: true, ..Default::default() });
        assert_eq!((f["trim_start"].as_str(), f["trim_end"].as_str(), f["rotate"].as_str(), f["keep_metadata"].as_str()), ("75.000", "120.500", "270", "true"));
        // A backwards trim is left out (the form says why before sending).
        let f = upload_form_fields(UploadFormValues { trim_start: Some(9.0), trim_end: Some(3.0), ..Default::default() });
        assert!(!f.contains_key("trim_start") && !f.contains_key("trim_end") && !f.contains_key("rotate"));
    }

    #[test]
    fn upload_form_matches_the_old_swift_mapping() {
        let f = upload_form_fields(UploadFormValues {
            title: "T".into(),
            category_id: Some(7),
            visibility: "public".into(),
            comments_enabled: true,
            check_site_duplicates: true,
            publish_at: Some(String::new()),
            thumbnail_token: Some("ab12".into()),
            subcategory_names: vec![" Fan art ".into(), "  ".into()],
            source_url: " https://youtu.be/x \n".into(),
            ..Default::default()
        });
        assert_eq!(f["title"], "T");
        assert_eq!(f["category_id"], "7");
        assert_eq!(f["is_adult"], "false");
        assert_eq!(f["comments_enabled"], "true");
        assert_eq!(f["check_site_duplicates"], "true");
        assert_eq!(f["thumbnail_token"], "ab12");
        assert_eq!(f["subcategory_names_json"], r#"["Fan art"]"#);
        assert_eq!(f["source_url"], "https://youtu.be/x");
        assert!(!f.contains_key("publish_at"));
        assert!(!f.contains_key("extra_category_names_json"));
        assert_eq!(f.len(), 14);
    }
}
