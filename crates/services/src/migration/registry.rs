use super::base::SourceAdapter;
use super::{ddbot, faoxima, wizwiz};

pub static ADAPTERS: [SourceAdapter; 3] = [wizwiz::ADAPTER, faoxima::ADAPTER, ddbot::ADAPTER];

pub fn get_adapter(slug: &str) -> Option<&'static SourceAdapter> {
    ADAPTERS.iter().find(|adapter| adapter.slug == slug)
}
