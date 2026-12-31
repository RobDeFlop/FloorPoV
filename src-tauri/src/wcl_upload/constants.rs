pub(crate) const BATCH_SIZE: usize = 100_000;
pub(crate) const PARSER_HARNESS_RESOURCE_PATH: &str = "bin/parser-harness.cjs";
pub(crate) const NODE_RESOURCE_PATH_WINDOWS_X64: &str = "bin/node/win-x64/node.exe";
pub(crate) const WCL_LOGIN_SERVICE: &str = "com.r0b.floorpov.wcl";
pub(crate) const WCL_LOGIN_SAVED_EMAIL_ACCOUNT: &str = "saved-email";
pub(crate) const WCL_LOGIN_SAVED_EMAIL_INDEX_ACCOUNT: &str = "saved-email-index";
pub(crate) const WCL_LOGIN_METADATA_LEGACY_FILE: &str = "wcl-login.json";
pub(crate) const LIVE_POLL_INTERVAL_MS: u64 = 1_000;
pub(crate) const LIVE_FLUSH_INTERVAL_MS: u64 = 5_000;
pub(crate) const LIVE_MAX_READ_LINES_PER_POLL: usize = 4_000;

#[cfg(target_os = "windows")]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x08000000;
