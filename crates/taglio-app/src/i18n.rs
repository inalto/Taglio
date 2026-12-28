//! Translation access for the user interface. `tr(key, english)` keeps the English text next to
//! its key; `tools/extract` style tests make sure the catalogs contain every key.
use std::borrow::Cow;
use std::sync::RwLock;

type Lookup = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;
static LOOKUP: RwLock<Option<Lookup>> = RwLock::new(None);

pub fn install(f: Option<Lookup>) {
    if let Ok(mut l) = LOOKUP.write() {
        *l = f;
    }
}
pub fn tr(key: &str, english: &'static str) -> Cow<'static, str> {
    LOOKUP.read().ok().and_then(|l| l.as_ref().and_then(|f| f(key))).map_or(Cow::Borrowed(english), Cow::Owned)
}
