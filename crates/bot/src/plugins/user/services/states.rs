pub const SERVICE_SEARCH_INPUT_STEP: &str = "SearchMyService";
pub const SERVICE_SEARCH_RESULTS_STEP: &str = "SearchMyServiceResults";
pub const SERVICE_SEARCH_QUERY_KEY: &str = "my_services_search_query";
pub const SERVICE_SEARCH_PAGE_KEY: &str = "my_services_search_page";
pub const SERVICE_SEARCH_RETURN_KEY: &str = "my_services_search_return";
pub const SEARCH_KEYS: [&str; 3] = [
    SERVICE_SEARCH_QUERY_KEY,
    SERVICE_SEARCH_PAGE_KEY,
    SERVICE_SEARCH_RETURN_KEY,
];
pub const SERVICE_SEARCH_PAGE_LIMIT: usize = 10;

pub const SERVICE_SEARCH_START_CALLBACK: &str = "ServiceSearchStart";
pub const SERVICE_SEARCH_AGAIN_CALLBACK: &str = "ServiceSearchAgain";
pub const SERVICE_SEARCH_CLEAR_CALLBACK: &str = "ServiceSearchClear";
pub const SERVICE_SEARCH_PAGE_PREFIX: &str = "ServiceSearchPage:";
pub const SERVICE_SEARCH_OPEN_PREFIX: &str = "ServiceSearchOpen:";
