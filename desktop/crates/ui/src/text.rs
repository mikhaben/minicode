use std::sync::Arc;

use gpui::FontFeatures;

pub fn tabular_nums() -> FontFeatures {
    FontFeatures(Arc::new(vec![("tnum".into(), 1)]))
}
