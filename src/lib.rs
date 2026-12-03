//! Google Drive on Pointman: every agent searches, lists, reads and downloads Drive's files (`drive`, and Word's and
//! PowerPoint's in `office`), writes Sheets' cells (`sheets`) and makes and edits Docs (`docs`), through Google's API
//! (`google`), with any number of Google accounts, each signed in
//! from the apps by redirect (`signin`) and kept in the vault as `gdrive.<label>`. Which account a call uses is
//! `accounts`'. The commands' params are proto/gdrive/v1/gdrive.proto's.
//! On a hosted Pointman, sign-ins use core's shared Google client, Pointman's own, and exchange and refresh through
//! core; a self-hosted one uses its own client, `gdrive.client`.

pub mod accounts;
pub mod docs;
pub mod drive;
pub mod google;
pub mod office;
pub mod sheets;
pub mod signin;
pub mod slides;

/// proto/gdrive/v1/gdrive.proto's messages, as buffa builds them (build.rs).
pub mod proto {
    pointman_extension::include_proto!();
}
pub use proto::gdrive::v1;

/// The vault item with a self-hosted Pointman's own Google OAuth client: every other `gdrive.<label>` is an account's
/// sign-in.
pub const CLIENT_ITEM: &str = "gdrive.client";

/// The provider the account form names as its `shared_client`: core's shared client for it is Pointman's own.
pub const PROVIDER: &str = "google";

/// Before an account's refresh token in the vault when Pointman's shared client signed it in: its refreshes go through
/// core. Without it, the account was signed in with `gdrive.client`.
pub const SHARED: &str = "shared:";

/// A list in words: `a`, `a and b`, `a, b and c`.
pub fn and(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// `1 file`, `2 files`.
pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}
