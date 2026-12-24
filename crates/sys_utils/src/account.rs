use std::sync::LazyLock;

static ACCOUNT_NAME: LazyLock<String> =
    LazyLock::new(|| read_account_name().unwrap_or_else(|| "You".to_string()));

/// The account's full name, or else its login name. Looked up once.
#[must_use]
pub fn account_name() -> &'static str {
    &ACCOUNT_NAME
}

#[cfg(unix)]
fn read_account_name() -> Option<String> {
    use nix::unistd::{Uid, User};

    let user = User::from_uid(Uid::current()).ok()??;
    let gecos = user.gecos.to_string_lossy();
    let full = gecos.split(',').next().unwrap_or_default().trim();
    Some(if full.is_empty() {
        user.name
    } else {
        full.to_string()
    })
}

#[cfg(not(unix))]
fn read_account_name() -> Option<String> {
    std::env::var("USERNAME").ok()
}
