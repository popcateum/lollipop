//! Interactive key tools run in private PTYs, independently of the node log stream.
mod artifacts;
#[cfg(feature = "key-sessions")]
mod deposits;
#[cfg(feature = "key-sessions")]
mod migration;
#[cfg(feature = "key-sessions")]
mod session;
#[cfg(feature = "key-sessions")]
mod wallet;

pub use artifacts::verify_binary;
pub const BUNDLED_RELEASES: &str = include_str!(concat!(env!("OUT_DIR"), "/releases.json"));
#[cfg(feature = "key-sessions")]
pub use deposits::{public_deposit_file, DepositTerms, PublicDeposit};
#[cfg(feature = "key-sessions")]
pub use migration::export_slashing_history;
#[cfg(feature = "key-sessions")]
pub use session::{KeyOutput, KeySessions, SigningHistory, WalletPasswords};
#[cfg(feature = "key-sessions")]
pub use wallet::{new_unlock_file, WalletEdit};
pub const ACCOUNTS_FILE: &str = "direct/accounts/all-accounts.keystore.json";
pub const MAINNET_DEPOSIT_PROFILE: &str =
    include_str!("../../../resources/deposit-network-mainnet.json");
